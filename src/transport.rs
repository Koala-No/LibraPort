use crate::codec::{self, Codec, Lines, TOTAL};
use anyhow::{Context, Result, ensure};
use futures_util::{StreamExt, stream::BoxStream};
use reqwest::{Client, Response, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value as V, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Channel {
    #[serde(skip)]
    pub revision: [u8; 12],
    #[serde(skip)]
    pub retired: Arc<std::sync::atomic::AtomicBool>,
    pub name: String,
    pub kind: String,
    pub url: String,
    pub model: String,
    #[serde(skip_serializing)]
    pub key: String,
    pub price: f64,
    pub input_price: Option<f64>,
    pub output_price: Option<f64>,
    pub cached_input_price: Option<f64>,
    pub reasoning_price: Option<f64>,
    pub models: Vec<String>,
}
#[derive(Clone, Copy, Default, Serialize)]
pub struct Rates {
    pub input: f64,
    pub output: f64,
    pub cached: f64,
    pub reasoning: f64,
}
impl Rates {
    fn valid(self) -> bool {
        [self.input, self.output, self.cached, self.reasoning]
            .iter()
            .all(|p| p.is_finite() && *p >= 0.)
    }
    pub fn ceiling(self, input: u64, output: u64) -> f64 {
        (input as f64 * self.input.max(self.cached)
            + output as f64 * self.output.max(self.reasoning))
            / 1e6
    }
}
impl Channel {
    pub fn rates(&self) -> Rates {
        let input = self.input_price.unwrap_or(self.price);
        let output = self.output_price.unwrap_or(self.price);
        Rates {
            input,
            output,
            cached: self.cached_input_price.unwrap_or(input),
            reasoning: self.reasoning_price.unwrap_or(output),
        }
    }
    pub fn api(&self) -> bool {
        matches!(self.kind.as_str(), "openai" | "anthropic")
    }
    fn request(&self, http: &Client, method: &str) -> Result<reqwest::RequestBuilder> {
        let url = Url::parse(&self.url)?;
        ensure!(
            (url.scheme() == "https"
                || url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1")))
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "invalid endpoint"
        );
        let target = format!("{}/{method}", self.url.trim_end_matches('/'));
        let r = if method == "models" {
            http.get(target)
        } else {
            http.post(target)
        };
        Ok(if self.kind == "anthropic" {
            r.header("anthropic-version", "2023-06-01")
                .header("x-api-key", &self.key)
        } else {
            r.bearer_auth(&self.key)
        })
    }
}
pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .tcp_nodelay(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(45))
        .timeout(Duration::from_secs(300))
        .build()?)
}
pub async fn read(mut response: Response) -> Result<V> {
    let mut bytes = vec![];
    while let Some(chunk) = response.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= TOTAL, "response limit");
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}
pub async fn probe(http: &Client, c: &mut Channel) -> Result<()> {
    ensure!(
        !c.name.trim().is_empty() && c.name.len() <= 80 && c.price >= 0. && c.rates().valid(),
        "invalid channel"
    );
    match c.kind.as_str() {
        "cli" => {
            c.url = crate::host::probe(&c.model, &c.url).await?;
        }
        "mcp" => {
            ensure!(!c.model.is_empty(), "missing client");
        }
        _ => {
            ensure!(
                c.api() && !c.key.is_empty() && !c.model.is_empty(),
                "missing API settings"
            );
            let mut query = Vec::<(String, String)>::new();
            c.models.clear();
            for page in 1..=32 {
                let res = c
                    .request(http, "models")?
                    .query(&query)
                    .timeout(Duration::from_secs(12))
                    .send()
                    .await?;
                if matches!(res.status().as_u16(), 404 | 405 | 501) {
                    break;
                }
                ensure!(res.status().is_success(), "probe failed");
                let data = read(res).await?;
                let items = [
                    &data["data"],
                    &data["models"],
                    &data["items"],
                    &data["result"]["items"],
                    &data,
                ]
                .into_iter()
                .find_map(V::as_array)
                .context("model list")?;
                c.models.extend(
                    items
                        .iter()
                        .filter_map(|v| v["id"].as_str().or(v["name"].as_str()).or(v.as_str()))
                        .map(|id| id.trim_start_matches("models/").to_owned()),
                );
                ensure!(c.models.len() <= 20000, "catalog too large");
                let next = if let Some(token) =
                    data["nextPageToken"].as_str().filter(|s| !s.is_empty())
                {
                    ("pageToken", token.to_owned())
                } else if let Some(cursor) = data["next_cursor"].as_str().filter(|s| !s.is_empty())
                {
                    ("cursor", cursor.to_owned())
                } else if data["has_more"] == true {
                    (
                        "after",
                        data["last_id"]
                            .as_str()
                            .or_else(|| items.last()?["id"].as_str())
                            .context("cursor")?
                            .to_owned(),
                    )
                } else if data["total_pages"].as_u64().is_some_and(|n| n > page) {
                    ("page", (page + 1).to_string())
                } else {
                    break;
                };
                let params = vec![(next.0.to_owned(), next.1)];
                ensure!(page < 32 && query != params, "catalog pagination limit");
                query = params;
            }
            if !c.models.contains(&c.model) {
                let anth = c.kind == "anthropic";
                let prefer_embeddings = c.model.to_ascii_lowercase().contains("embed");
                for embed in [prefer_embeddings, !prefer_embeddings] {
                    if anth && embed {
                        continue;
                    }
                    let method = if embed {
                        "embeddings"
                    } else if anth {
                        "messages"
                    } else {
                        "chat/completions"
                    };
                    let body = if embed {
                        json!({"model":c.model,"input":"OK"})
                    } else {
                        codec::dialect(
                            json!({"max_tokens":1,"messages":[{"role":"user","content":"OK"}]}),
                            &c.url,
                            &c.model,
                            anth,
                        )?
                    };
                    let res = c
                        .request(http, method)?
                        .json(&body)
                        .timeout(Duration::from_secs(12))
                        .send()
                        .await?;
                    if !anth && matches!(res.status().as_u16(), 400 | 404 | 405 | 422 | 501) {
                        continue;
                    }
                    ensure!(res.status().is_success(), "unknown model");
                    let reply = read(res).await?;
                    ensure!(
                        reply["error"].is_null()
                            && if embed {
                                reply["data"][0]["embedding"]
                                    .as_array()
                                    .is_some_and(|a| !a.is_empty())
                            } else if anth {
                                reply["content"].is_array()
                            } else {
                                reply["choices"][0]["message"].is_object()
                            },
                        "bad model response"
                    );
                    c.models.push(c.model.clone());
                    break;
                }
                ensure!(c.models.contains(&c.model), "unknown model");
            }
        }
    }
    Ok(())
}
#[derive(Default, Clone)]
pub struct Pool(Arc<Mutex<HashMap<String, Health>>>);
#[derive(Default)]
struct Health {
    failures: usize,
    until: Option<Instant>,
    probing: bool,
    ewma: Option<f64>,
    generation: u64,
}
// A dropped probe (client cancellation or payload rejection) reopens the gate.
struct Attempt<'a> {
    pool: &'a Pool,
    name: &'a str,
    generation: u64,
    probe: bool,
}
impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if self.probe
            && let Ok(mut map) = self.pool.0.lock()
            && let Some(h) = map.get_mut(self.name)
            && h.generation == self.generation
        {
            h.probing = false;
        }
    }
}
impl Attempt<'_> {
    fn record(self, success: bool, elapsed: Duration) {
        let Ok(mut map) = self.pool.0.lock() else {
            return;
        };
        let Some(h) = map.get_mut(self.name) else {
            return;
        };
        if h.generation != self.generation {
            return;
        }
        h.probing = false;
        if success {
            let sample = elapsed.as_secs_f64() * 1000.;
            h.ewma = Some(h.ewma.map_or(sample, |old| old * 0.8 + sample * 0.2));
            h.until = None;
            h.failures = 0;
            if self.probe {
                h.generation += 1;
            }
        } else {
            h.until = Some(Instant::now() + Duration::from_secs([60, 300, 900][h.failures.min(2)]));
            h.failures += 1;
            h.generation += 1;
        }
    }
}
#[derive(Default, Serialize)]
pub struct Metrics {
    pub attempts: Vec<V>,
    pub usage: V,
    pub ttft: u128,
    pub channel: String,
    pub rates: Rates,
    pub status: u16,
}
pub type Stats = Arc<Mutex<Metrics>>;
pub type Pump = BoxStream<'static, Result<String>>;
fn accounting(usage: &V) -> V {
    let mut result = V::Null;
    for key in [
        "prompt_tokens",
        "completion_tokens",
        "total_tokens",
        "input_tokens",
        "output_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
        "reasoning_tokens",
        "cached_tokens",
    ] {
        if usage[key].is_u64() {
            result[key] = usage[key].clone();
        }
    }
    for (group, key) in [
        ("prompt_tokens_details", "cached_tokens"),
        ("input_tokens_details", "cached_tokens"),
        ("output_tokens_details", "reasoning_tokens"),
        ("completion_tokens_details", "reasoning_tokens"),
    ] {
        if usage[group][key].is_u64() {
            result[group][key] = usage[group][key].clone();
        }
    }
    result
}
#[derive(Clone, Copy, PartialEq)]
pub enum Protocol {
    Chat,
    Messages,
    Responses,
    Embeddings,
}
fn pump(mut r: Response, stream: bool, anth: bool, protocol: Protocol, stats: Stats) -> Pump {
    Box::pin(async_stream::try_stream! {
        let native=anth&&protocol==Protocol::Messages;
        let mut codec=Codec::default();
        if !stream {
            let v=read(r).await?;
            let result=if native {
                v["content"].as_array().context("missing content")?;
                codec.usage=v["usage"].clone();v
            }else if protocol==Protocol::Embeddings {
                v["data"].as_array().context("bad embedding")?;
                codec.usage=v["usage"].clone();
                v
            } else {
                let chat=codec.normalize(v,false,anth)?;
                chat["choices"][0]["message"].as_object().context("missing completion")?;
                chat
            };
            if let Ok(mut m)=stats.lock(){m.usage=accounting(&codec.usage);}
            yield result.to_string();
        } else {
            let mut lines=Lines::default();
            let mut prelude=String::new();
            let mut started=false;
            while let Some(chunk)=tokio::time::timeout(Duration::from_secs(30),r.chunk()).await?? {
                for line in lines.feed(&chunk)? {
                    if let Some(mut frame)=codec.sse(&line,anth)? {
                        if let Ok(mut m)=stats.lock(){m.usage=accounting(&codec.usage);}
                        if !started {
                            let v:V=serde_json::from_str(frame.trim_start_matches("data: ").trim())?;
                            let delta=&v["choices"][0]["delta"];
                            started=["content","reasoning_content","refusal"].iter().any(|k|delta[*k].as_str().is_some_and(|x|!x.is_empty())) || delta["tool_calls"].is_array() || delta["function_call"].is_object() || !v["choices"][0]["finish_reason"].is_null();
                        }
                        if native {
                            let payload=line.strip_prefix("data:").context("event")?.trim();
                            let original:V=serde_json::from_str(payload)?;
                            let kind=original["type"].as_str().filter(|t|t.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_')).context("invalid event")?;
                            frame=format!("event: {kind}\ndata: {payload}\n\n");
                        }
                        if !prelude.is_empty()||!started {
                            prelude.push_str(&frame);
                            if prelude.len()>codec::FRAME {Err(anyhow::anyhow!("prelude too large"))?;}
                            if !started {continue;}
                            yield std::mem::take(&mut prelude);
                        } else {yield frame;}
                        if codec.done{return;}
                    }
                }
            }
            Err(anyhow::anyhow!("truncated stream"))?;
        }
    })
}
impl Pool {
    pub fn reset(&self, name: &str) {
        if let Ok(mut map) = self.0.lock()
            && let Some(health) = map.get_mut(name)
        {
            *health = Health {
                generation: health.generation.wrapping_add(1),
                ..Default::default()
            };
        }
    }
    fn enter<'a>(&'a self, channel: &'a Channel) -> Option<Attempt<'a>> {
        let mut map = self.0.lock().ok()?;
        if channel.retired.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        let name = channel.name.as_str();
        let h = map.entry(name.into()).or_default();
        if h.probing || h.until.is_some_and(|t| t > Instant::now()) {
            return None;
        }
        h.probing = h.until.is_some();
        Some(Attempt {
            pool: self,
            name,
            generation: h.generation,
            probe: h.probing,
        })
    }
    pub fn order(&self, channels: &mut [Channel], strategy: &str) {
        if strategy == "priority" {
            return;
        }
        let Ok(map) = self.0.lock() else { return };
        let ttft = |c: &Channel| {
            map.get(&c.name)
                .and_then(|h| h.ewma)
                .unwrap_or(f64::INFINITY)
        };
        let price = |c: &Channel| c.rates().input + c.rates().output;
        channels.sort_by(|a, b| {
            if strategy == "lowest_cost" {
                return price(a)
                    .total_cmp(&price(b))
                    .then_with(|| ttft(a).total_cmp(&ttft(b)));
            }
            ttft(a).total_cmp(&ttft(b))
        });
    }
    pub fn health(&self) -> V {
        let mut result = json!({});
        if let Ok(map) = self.0.lock() {
            for (name, h) in map.iter() {
                let left = h
                    .until
                    .map(|t| t.saturating_duration_since(Instant::now()))
                    .unwrap_or_default();
                let state = if h.until.is_none() {
                    "healthy"
                } else if left.is_zero() {
                    "half_open"
                } else {
                    "cooling"
                };
                result[name] = json!({"state":state,"ttft_ms":h.ewma,"seconds":left.as_secs_f64().ceil() as u64});
            }
        }
        result
    }
    pub async fn start(
        &self,
        http: &Client,
        channels: Vec<Channel>,
        body: V,
        protocol: Protocol,
        stats: Stats,
    ) -> Result<Pump, u16> {
        let start = Instant::now();
        let embedding = protocol == Protocol::Embeddings;
        let mut last = 503;
        for c in channels {
            let t = Instant::now();
            let Some(attempt) = self.enter(&c) else {
                continue;
            };
            let anth = c.kind == "anthropic";
            if anth && embedding {
                continue;
            }
            let native = anth && protocol == Protocol::Messages;
            let stream = body["stream"] == true && !embedding;
            let translate = matches!(protocol, Protocol::Messages | Protocol::Responses) && !native;
            let payload = if native {
                let mut request = body.clone();
                request["model"] = json!(c.model);
                request
            } else {
                let chat = if translate {
                    crate::wire::request(&body, protocol == Protocol::Messages)
                        .map_err(|_| 400u16)?
                } else {
                    body.clone()
                };
                codec::dialect(chat, &c.url, &c.model, anth).map_err(|_| 400u16)?
            };
            if payload.to_string().len() > TOTAL {
                return Err(413);
            }
            let method = if embedding {
                "embeddings"
            } else if anth {
                "messages"
            } else {
                "chat/completions"
            };
            let req = c.request(http, method).map_err(|_| 400u16)?.json(&payload);
            if let Ok(mut m) = stats.lock() {
                m.usage = V::Null;
                m.channel = c.name.clone();
                m.rates = c.rates();
            }
            let mut ready = None;
            last = match req.send().await {
                Ok(r) if r.status().is_success() => {
                    let mut p = pump(r, stream, anth, protocol, stats.clone());
                    if translate {
                        let mut output = crate::output::Output::new(
                            protocol == Protocol::Messages,
                            crate::room::field(&body, "model").to_owned(),
                        )
                        .map_err(|_| 500u16)?;
                        p = p
                            .map(move |frame| frame.and_then(|s| output.convert(s, stream)))
                            .boxed();
                    }
                    match p.next().await {
                        Some(Ok(first)) => {
                            ready = Some(
                                futures_util::stream::once(async move { Ok(first) })
                                    .chain(p)
                                    .boxed(),
                            );
                            200
                        }
                        _ => 502,
                    }
                }
                Ok(r) => r.status().as_u16(),
                Err(_) => 504,
            };
            if let Ok(mut m) = stats.lock() {
                m.attempts
                    .push(json!({"name":c.name,"status":last,"ms":t.elapsed().as_millis()}));
                m.status = last;
                if ready.is_some() {
                    m.ttft = start.elapsed().as_millis();
                }
            }
            if let Some(p) = ready {
                attempt.record(true, t.elapsed());
                return Ok(p);
            }
            if last != 429 && last < 500 {
                return Err(last);
            }
            attempt.record(false, t.elapsed());
        }
        Err(last)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::post};
    #[tokio::test]
    async fn chaos_disconnect() -> Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        struct Disconnect(tokio::sync::mpsc::Sender<()>);
        impl Drop for Disconnect {
            fn drop(&mut self) {
                let _ = self.0.try_send(());
            }
        }
        let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(1);
        let router=Router::new().route("/chat/completions",post(move ||{
            let guard=tx.clone();
            async move {
                axum::body::Body::from_stream(async_stream::stream!{
                    let _guard=Disconnect(guard);
                    yield Ok::<_,std::io::Error>("data: {\"choices\":[{\"delta\":{\"content\":\"A\"}}]}\n\n");
                    std::future::pending::<()>().await;
                })
            }
        }));
        let task = tokio::spawn(async move { axum::serve(listener, router).await });
        let c = Channel {
            url: format!("http://{addr}"),
            ..Default::default()
        };
        let stream = Pool::default()
            .start(
                &client()?,
                vec![c],
                json!({"stream":true}),
                Protocol::Chat,
                Stats::default(),
            )
            .await
            .map_err(|_| anyhow::anyhow!("start"))?;
        assert!(rx.try_recv().is_err());
        drop(stream);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), rx.recv()).await?,
            Some(())
        );
        task.abort();
        Ok(())
    }
    #[tokio::test]
    async fn chaos_first_byte() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut router = Router::new()
            .route(
                "/empty/chat/completions",
                post(|| async {
                    r#"data: {"choices":[{"delta":{"role":"assistant"}}]}

"#
                }),
            )
            .route(
                "/a/chat/completions",
                post(|| async { axum::http::StatusCode::TOO_MANY_REQUESTS }),
            )
            .route(
                "/b/chat/completions",
                post(|| async {
                    "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n"
                }),
            );
        for code in [400, 413, 415, 422, 503] {
            router = router.route(
                &format!("/{code}/chat/completions"),
                post(move || async move { axum::http::StatusCode::from_u16(code).unwrap() }),
            );
        }
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let channels = ["a", "b"].map(|name| Channel {
            name: name.into(),
            url: format!("http://{addr}/{name}"),
            ..Default::default()
        });
        for name in ["400", "413", "415", "422", "503", "empty"] {
            let pool = Pool::default();
            let mut chain = channels.to_vec();
            chain[0].url = format!("http://{addr}/{name}");
            let result = pool
                .start(
                    &client().unwrap(),
                    chain,
                    json!({"stream":true}),
                    Protocol::Chat,
                    Stats::default(),
                )
                .await;
            assert_eq!(result.is_err(), name.starts_with('4'));
            assert_eq!(
                pool.health()["a"]["state"] == "healthy",
                name.starts_with('4')
            );
        }
        let stats = Stats::default();
        let mut stream = Pool::default()
            .start(
                &client().unwrap(),
                channels.to_vec(),
                json!({"stream":true}),
                Protocol::Chat,
                stats.clone(),
            )
            .await
            .unwrap();
        assert!(stream.next().await.unwrap().unwrap().contains("ok"));
        assert_eq!(stats.lock().unwrap().attempts.len(), 2);
    }
}

#[tokio::test]
async fn v03_half_open() -> Result<()> {
    use axum::{Router, routing::post};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let app = Router::new().route(
        "/chat/completions",
        post(move || {
            let index = calls.fetch_add(1, Ordering::Relaxed);
            async move {
                tokio::time::sleep(Duration::from_millis(25)).await;
                if index < 2 {
                    (axum::http::StatusCode::SERVICE_UNAVAILABLE, "")
                } else {
                    (
                        axum::http::StatusCode::OK,
                        r#"{"choices":[{"message":{"content":"ok"}}]}"#,
                    )
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let upstream = Channel {
        name: "local".into(),
        url: format!("http://{}", listener.local_addr()?),
        ..Default::default()
    };
    tokio::spawn(async move { axum::serve(listener, app).await });
    let pool = Pool::default();
    let http = client()?;
    let request = || {
        pool.start(
            &http,
            vec![upstream.clone()],
            json!({"messages":[]}),
            Protocol::Chat,
            Stats::default(),
        )
    };
    assert!(request().await.is_err());
    for (seconds, success) in [(60, false), (300, true)] {
        assert_eq!(pool.health()["local"]["seconds"], seconds);
        pool.0.lock().unwrap().get_mut("local").unwrap().until = Some(Instant::now());
        assert_eq!(pool.health()["local"]["state"], "half_open");
        let before = count.load(Ordering::Relaxed);
        let (one, two) = tokio::join!(request(), request());
        assert_eq!(one.is_ok() || two.is_ok(), success);
        assert_eq!(count.load(Ordering::Relaxed), before + 1);
    }
    assert_eq!(pool.health()["local"]["state"], "healthy");
    assert!(pool.health()["local"]["ttft_ms"].is_number());
    Ok(())
}

#[tokio::test]
async fn v05_adaptive_routing() -> Result<()> {
    use axum::{Json, Router, routing::post};
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", socket.local_addr()?);
    let app = Router::new().route(
        "/chat/completions",
        post(|| async { Json(json!({"choices":[{"message":{"content":"ok"}}]})) }),
    );
    tokio::spawn(async move { axum::serve(socket, app).await });
    let pool = Pool::default();
    let http = client()?;
    let channel = |name: &str, price| Channel {
        name: name.into(),
        price,
        url: url.clone(),
        model: "mock".into(),
        kind: "openai".into(),
        ..Default::default()
    };
    let candidates = vec![
        channel("unmeasured", 2.),
        channel("low", 1.),
        channel("fast", 3.),
    ];
    let call = |strategy: &str| {
        let mut chain = candidates.clone();
        pool.order(&mut chain, strategy);
        let stats = Stats::default();
        let request = pool.start(
            &http,
            chain,
            json!({"messages":[]}),
            Protocol::Chat,
            stats.clone(),
        );
        async move {
            drop(request.await.unwrap());
            stats.lock().unwrap().channel.clone()
        }
    };
    assert_eq!(call("priority").await, "unmeasured");
    {
        let mut map = pool.0.lock().unwrap();
        map.clear();
        for (name, time) in [("low", 150.), ("fast", 1.)] {
            map.entry(name.into()).or_default().ewma = Some(time);
        }
    }
    assert_eq!(call("lowest_ttft").await, "fast");
    assert_eq!(call("lowest_cost").await, "low");
    pool.0.lock().unwrap().get_mut("fast").unwrap().until =
        Some(Instant::now() + Duration::from_secs(60));
    assert_eq!(call("lowest_ttft").await, "low");
    pool.0.lock().unwrap().get_mut("fast").unwrap().until = Some(Instant::now());
    let (one, two) = tokio::join!(call("lowest_ttft"), call("lowest_ttft"));
    assert_ne!(one, two);
    Ok(())
}
