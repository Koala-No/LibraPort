use crate::{
    codec, host,
    room::{Hub, ROLES, field},
    transport::{self, Channel},
};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode as Code},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::StreamExt;
use serde_json::{Value as V, json};
use std::time::{Duration, Instant};
fn local(headers: &HeaderMap) -> bool {
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    (host.split(':').next() == Some("localhost")
        || host
            .parse::<std::net::SocketAddr>()
            .is_ok_and(|a| a.ip().is_loopback())
        || host == "127.0.0.1")
        && headers
            .get("origin")
            .is_none_or(|o| o == format!("http://{host}").as_str())
}
pub(crate) fn authorized(headers: &HeaderMap) -> bool {
    local(headers)
        && match std::env::var("LIBRAPORT_ADMIN_TOKEN") {
            Ok(token) => !token.is_empty() && bearer(headers) == token,
            Err(std::env::VarError::NotPresent) => true,
            Err(_) => false,
        }
}
fn bearer(headers: &HeaderMap) -> &str {
    headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .unwrap_or_default()
}
async fn models(
    State(h): State<Hub>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<Response, Code> {
    gateway(h, headers, uri, V::Null).await
}
async fn completion(
    State(h): State<Hub>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    Json(body): Json<V>,
) -> Result<Response, Code> {
    gateway(h, headers, uri, body).await
}
enum Prepared {
    Models(Response),
    Call(crate::vault::Ticket, Vec<Channel>, V),
}
fn prepare(
    h: Hub,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: V,
    request: String,
) -> Result<Prepared, Code> {
    let routes = h.db.routes().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    let all: Vec<_> = routes
        .channels
        .iter()
        .filter(|c| c.api())
        .cloned()
        .collect();
    let aliases = routes
        .bindings
        .keys()
        .filter_map(|r| r.strip_prefix("alias:"));
    let endpoint = uri.path();
    let reserve = |channels: &mut Vec<Channel>| {
        h.db.admit(
            headers
                .get("x-api-key")
                .and_then(|s| s.to_str().ok())
                .unwrap_or_else(|| bearer(&headers)),
            &body,
            request,
            endpoint,
            &routes,
            channels,
        )
        .map_err(|e| match e.to_string().as_str() {
            "model denied" => Code::FORBIDDEN,
            "routing changed" | "writer unavailable" => Code::SERVICE_UNAVAILABLE,
            "quota exhausted" | "rate or budget" => Code::TOO_MANY_REQUESTS,
            _ => Code::UNAUTHORIZED,
        })
    };
    if uri.path() == "/v1/models" {
        let mut ticket = reserve(&mut Vec::new())?;
        let mut names = vec!["libraport/judge".to_owned(), "libraport/auto".into()];
        names.extend(
            ROLES
                .iter()
                .map(|r| format!("libraport/{}", r.to_lowercase())),
        );
        names.extend(aliases.map(str::to_owned));
        for c in all {
            names.extend(c.models);
        }
        names.retain(|n| ticket.models.is_empty() || ticket.models.contains(n));
        names.sort();
        names.dedup();
        ticket.finished = true;
        if let Ok(mut stats) = ticket.stats.lock() {
            stats.status = 200;
        }
        return Ok(Prepared::Models(Json(json!({"object":"list","data":names.into_iter().map(|id|json!({"id":id,"object":"model","owned_by":"libraport"})).collect::<Vec<_>>()})).into_response()));
    }
    let model = body["model"].as_str().ok_or(Code::BAD_REQUEST)?;
    let route = if model == "libraport/auto" {
        model.to_owned()
    } else {
        format!("alias:{model}")
    };
    let mut channels = match model {
        _ if routes.bindings.contains_key(&route) => routes
            .chain(&route)
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?,
        name if ROLES
            .iter()
            .any(|r| name == format!("libraport/{}", r.to_lowercase())) =>
        {
            let role = ROLES
                .iter()
                .find(|r| name.ends_with(&r.to_lowercase()))
                .ok_or(Code::BAD_REQUEST)?;
            routes
                .chain(role)
                .map_err(|_| Code::SERVICE_UNAVAILABLE)?
                .into_iter()
                .filter(Channel::api)
                .collect()
        }
        "libraport/auto" => all,
        _ => all
            .into_iter()
            .filter(|c| c.models.iter().any(|s| s == model))
            .map(|mut c| {
                c.model = model.into();
                c
            })
            .collect(),
    };
    if endpoint.ends_with("embeddings") {
        channels.retain(|c| c.kind != "anthropic");
    }
    if let Some(strategy) = routes.strategies.get(&route) {
        h.pool.order(&mut channels, strategy);
    }
    let ticket = reserve(&mut channels)?;
    Ok::<_, Code>(Prepared::Call(ticket, channels, body))
}
async fn gateway(
    h: Hub,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: V,
) -> Result<Response, Code> {
    if uri.path() != "/v1/models" && !body["model"].is_string() {
        return Err(Code::BAD_REQUEST);
    }
    let request = headers
        .get("x-libraport-request-id")
        .ok_or(Code::INTERNAL_SERVER_ERROR)?
        .to_str()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .to_owned();
    let ready = prepare(h.clone(), headers, uri.clone(), body, request)?;
    let (mut ticket, channels, body) = match ready {
        Prepared::Models(response) => return Ok(response),
        Prepared::Call(t, c, b) => (t, c, b),
    };
    let embedding = uri.path().ends_with("embeddings");
    let stream = !embedding && body["stream"] == true;
    let protocol = match uri.path() {
        "/v1/messages" => transport::Protocol::Messages,
        "/v1/responses" => transport::Protocol::Responses,
        "/v1/embeddings" => transport::Protocol::Embeddings,
        _ => transport::Protocol::Chat,
    };
    let mut stopping = h.stopping.subscribe();
    let mut upstream = tokio::select! {
        _=stopping.wait_for(|v|*v)=>return Err(Code::SERVICE_UNAVAILABLE),
        result=h.pool.start(&h.http,channels,body,protocol,ticket.stats.clone())=>result
    }
    .map_err(|s| {
        if let Ok(mut m) = ticket.stats.lock() {
            m.status = s;
        }
        Code::from_u16(s).unwrap_or(Code::BAD_GATEWAY)
    })?;
    let active = stream.then(|| crate::metrics::Active::new(h.active.clone()));
    let data = async_stream::stream! {
        let _active=active;
        loop {
            let frame=tokio::select!{
                _=stopping.wait_for(|v|*v)=>return,
                next=upstream.next()=>next
            };
            let Some(frame)=frame else {break};
            match frame {
                Ok(s)=>{
                    ticket.output_bytes+=s.len();
                    yield Ok::<_,std::io::Error>(s);
                },
                Err(_)=>{
                    if let Ok(mut m)=ticket.stats.lock(){m.status=502;}
                    yield Err(std::io::Error::other("upstream interrupted"));
                    return;
                }
            }
        }
        ticket.finished=true;
        drop(ticket);
    };
    Ok((
        [
            (
                "content-type",
                if stream {
                    "text/event-stream; charset=utf-8"
                } else {
                    "application/json; charset=utf-8"
                },
            ),
            ("cache-control", "no-store"),
        ],
        Body::from_stream(data),
    )
        .into_response())
}
pub async fn readiness(h: &Hub) -> Result<V> {
    let mut results = vec![];
    for tool in ["gemini", "codex", "claude"] {
        let path = host::probe(tool, "").await.ok();
        results.push(json!({"name":tool,"ok":path.is_some(),"path":path}));
    }
    for mut c in h.db.run(crate::vault::Vault::channels).await? {
        let ok = probe(h, &mut c).await.is_ok();
        results.push(json!({"name":c.name,"ok":ok}));
    }
    Ok(json!(results))
}
async fn probe(h: &Hub, c: &mut Channel) -> Result<()> {
    if c.kind == "mcp" {
        ensure!(
            h.clients.lock().is_ok_and(|m| m
                .get(&c.model)
                .is_some_and(|t| t.elapsed() < Duration::from_secs(600))),
            "connect client first"
        );
    }
    transport::probe(&h.http, c).await
}
async fn admin(
    State(h): State<Hub>,
    Path(op): Path<String>,
    headers: HeaderMap,
    Json(v): Json<V>,
) -> Result<Json<V>, Code> {
    if !authorized(&headers)
        || headers.get("x-libraport").is_none_or(|v| v != "console") && bearer(&headers).is_empty()
    {
        return Err(Code::FORBIDDEN);
    }
    operation(&h, &op, v)
        .await
        .map(Json)
        .map_err(|_| Code::UNPROCESSABLE_ENTITY)
}
async fn operation(h: &Hub, op: &str, v: V) -> Result<V> {
    let db = &h.db;
    let id = field(&v, "id");
    match op {
        "probe" => return readiness(h).await,
        "save" => {
            let mut c: Channel = serde_json::from_value(v)?;
            c.models.clear();
            if let Some(old) = db
                .run(crate::vault::Vault::channels)
                .await?
                .into_iter()
                .find(|x| x.name == c.name)
            {
                ensure!(c.kind == old.kind, "use new name");
                if c.api() && c.key.is_empty() && old.url == c.url {
                    c.key = old.key;
                }
            }
            probe(h, &mut c).await?;
            let name = c.name.clone();
            if db.run(move |db| db.save(&c)).await? {
                h.pool.reset(&name);
            }
        }
        "bind" | "alias" => {
            let strategy = v.get("strategy").cloned().unwrap_or(json!("priority"));
            ensure!(
                matches!(
                    strategy.as_str(),
                    Some("priority" | "lowest_ttft" | "lowest_cost")
                ),
                "strategy"
            );
            if op == "alias" && id == "libraport/auto" {
                ensure!(v.get("chain").is_none(), "auto uses all channels");
                db.run(move |db| {
                    db.change(|tx| {
                        tx.execute(
                            "INSERT OR REPLACE INTO strategies VALUES('libraport/auto',?)",
                            [strategy.as_str()],
                        )?;
                        Ok(())
                    })
                })
                .await?;
                return Ok(json!({"ok":true}));
            }
            let alias = format!("alias:{id}");
            let role = if op == "alias" {
                ensure!(
                    !id.is_empty()
                        && id.len() <= 120
                        && !id.starts_with("libraport/")
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b)),
                    "alias"
                );
                alias.as_str()
            } else {
                let r = field(&v, "role");
                ensure!(ROLES.contains(&r), "role");
                r
            };
            let names: Vec<String> = serde_json::from_value(v["chain"].clone())?;
            ensure!(!names.is_empty() && names.len() <= 16, "chain");
            let mut all = db.run(crate::vault::Vault::channels).await?;
            for name in &names {
                let c = all
                    .iter_mut()
                    .find(|c| c.name == *name)
                    .context("channel")?;
                ensure!(
                    (role != "Judge" && op != "alias") || c.api(),
                    "Judge requires API"
                );
                probe(h, c).await?;
            }
            let role = role.to_owned();
            db.run(move |db| {
                db.change(|tx| {
                    for name in names {
                        let present: bool = tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM channels WHERE name=?)",
                            [name],
                            |r| r.get(0),
                        )?;
                        ensure!(present, "channel removed");
                    }
                    tx.execute(
                        "INSERT OR REPLACE INTO bindings VALUES(?,?)",
                        [&role, &v["chain"].to_string()],
                    )?;
                    if role.starts_with("alias:") {
                        tx.execute(
                            "INSERT OR REPLACE INTO strategies VALUES(?,?)",
                            rusqlite::params![role, strategy.as_str()],
                        )?;
                    }
                    Ok(())
                })
            })
            .await?;
        }
        "apply" | "discard" => {
            return crate::worktree::resolve(h.clone(), id.into(), op == "apply").await;
        }
        _ => {
            let h = h.clone();
            let op = op.to_owned();
            return tokio::task::spawn_blocking(move || local_operation(&h, &op, v)).await?;
        }
    }
    Ok(json!({"ok":true}))
}
fn local_operation(h: &Hub, op: &str, v: V) -> Result<V> {
    let id = field(&v, "id");
    let db = &h.db;
    match op {
        "unalias" => db.change(|tx| {
            tx.execute("DELETE FROM bindings WHERE role=?", [format!("alias:{id}")])?;
            Ok(())
        })?,
        "state" => {
            let channels = db.rows("SELECT config FROM channels ORDER BY rowid")?;
            let mut health = h.pool.health();
            for channel in &channels {
                let name = field(channel, "name");
                if health[name].is_null() {
                    health[name] = json!({"state":"healthy","ttft_ms":null,"seconds":0});
                }
            }
            let cooldowns = channels
                .iter()
                .map(|c| {
                    let name = field(c, "name");
                    (name.to_owned(), health[name]["seconds"].clone())
                })
                .collect::<serde_json::Map<_, _>>();
            return Ok(json!({
                "channels":channels,"cooldowns":cooldowns,
                "roles":db.rows("SELECT json_object('role',role,'chain',json(chain)) FROM bindings WHERE role NOT LIKE 'alias:%'")?,
                "auto_strategy":db.routes()?.strategies.get("libraport/auto").map(String::as_str).unwrap_or("priority"),
                "aliases":db.rows("SELECT json_object('name',substr(role,7),'chain',json(chain),'strategy',coalesce(strategy,'priority')) FROM bindings LEFT JOIN strategies USING(role) WHERE role LIKE 'alias:%'")?,
                "samples":db.rows("SELECT json_object('id',rowid,'keyid',keyid,'expires',expires,'ttl',expires-unixepoch(),'prompt',substr(prompt,1,16384),'truncated',length(prompt)>16384) FROM samples WHERE expires>unixepoch() ORDER BY rowid DESC LIMIT 50")?,
                "keys":db.rows("SELECT json_object('id',id,'remaining',remaining,'expires',expires,'consumer',coalesce(consumer,'local'),'models',json(coalesce(models,'[]')),'rpm',rpm,'daily',daily) FROM keys LEFT JOIN policies ON keyid=id")?,
                "health":health,"threads":h.list()?,"leases":leases(h)?,
                "ledger":db.rows("SELECT json_set(details,'$.started',started,'$.request_id',id) FROM billing ORDER BY seq DESC LIMIT 50")?,
                "binary":std::env::current_exe()?,"workspace":std::env::current_dir()?
            }));
        }
        "delete" => {
            db.change(|tx|{
            tx.execute("DELETE FROM bindings WHERE EXISTS(SELECT 1 FROM json_each(bindings.chain) WHERE value=?)",[id])?;
            tx.execute("DELETE FROM channels WHERE name=?",[id])?;
            Ok(())
        })?;
            h.pool.reset(id);
        }
        "issue" => return db.issue(&v),
        "revoke" => db.change(|tx| {
            tx.execute("DELETE FROM keys WHERE id=?", [id])?;
            Ok(())
        })?,
        "sample" => db.change(|tx| {
            let seconds = v["seconds"].as_u64().unwrap_or_default().min(900);
            tx.execute(
                "UPDATE keys SET expires=unixepoch()+? WHERE id=?",
                rusqlite::params![seconds, id],
            )?;
            if seconds == 0 {
                tx.execute("DELETE FROM samples WHERE keyid=?", [id])?;
            }
            Ok(())
        })?,

        "clear" => {
            let mut rooms = h.rooms()?;
            ensure!(
                rooms.get(id).is_none_or(|r| !r.isolated
                    && !r.resolving
                    && matches!(r.state.as_str(), "Done" | "NeedsHuman")),
                "running"
            );
            db.tx(|tx|{tx.execute("INSERT INTO events(thread,at,meta) VALUES(?,unixepoch(),json_object('kind','cleared'))",[id])?;Ok(())})?;
            rooms.remove(id);
        }
        _ => return tool(h, op, v),
    }
    Ok(json!({"ok":true}))
}
fn leases(h: &Hub) -> Result<Vec<V>> {
    h.db.rows("SELECT json_object('path',path,'thread',thread,'writer',writer) FROM active_leases")
}
const TOOLS: [(&str, &str); 7] = [
    ("thread_list", "List shared threads"),
    ("thread_read", "Read events by thread"),
    (
        "thread_post",
        "Post text or claim/reply to a ticket with client and ticket",
    ),
    ("dispatch_task", "Run text in an absolute workspace"),
    ("consult_specialist", "Ask a question in a running thread"),
    ("lease_status", "List active workspace writers"),
    ("pending_consultations", "List tickets awaiting a client"),
];
fn tool(h: &Hub, name: &str, mut args: V) -> Result<V> {
    ensure!(args.is_object(), "arguments");
    let id = field(&args, "thread").to_owned();
    match name {
        "thread_list" => h.list(),
        "thread_read" => {
            let rooms = h.rooms()?;
            let room = rooms.get(&id).context("unknown thread")?;
            Ok(json!({"events":room.events,"state":room.state,"pending":room.pending}))
        }
        "thread_post" => h.post(&id, &args),
        "consult_specialist" => {
            args["action"] = json!("consult");
            h.post(&id, &args)
        }
        "dispatch_task" => h.dispatch(&args),
        "lease_status" => Ok(json!(leases(h)?)),
        "pending_consultations" => Ok(json!(
            h.rooms()?
                .iter()
                .filter(|(_, r)| r.pending.is_object())
                .map(|(id, r)| json!({"thread":id,"pending":r.pending}))
                .collect::<Vec<_>>()
        )),
        _ => bail!("unknown tool"),
    }
}
fn schema(name: &str) -> V {
    let thread = json!({"type":"string","description":"Thread ID from thread_list"});
    let text =
        json!({"type":"string","description":"Task, question or reply text","maxLength":32768});
    let (properties, required) = match name {
        "thread_read" => (json!({"thread":thread}), vec!["thread"]),
        "consult_specialist" => (json!({"thread":thread,"text":text}), vec!["thread", "text"]),
        "thread_post" => (
            json!({
                "thread":thread,"text":text,
                "action":{"type":"string","description":"Defaults to post","enum":["post","claim","reply","pause","resume","transfer","stop","consult"]},
                "writer":{"type":"string","description":"New write seat for transfer","enum":["Executor","Specialist"]},
                "client":{"type":"string","description":"Client name for claim or reply"},
                "ticket":{"type":"string","description":"Pending ticket ID for claim or reply"}
            }),
            vec!["thread"],
        ),
        "dispatch_task" => (
            json!({
                "text":text,"workspace":{"type":"string","description":"Absolute directory, defaults to the server working directory"},
                "isolate":{"type":"boolean","description":"Use a detached Git worktree at HEAD"},
                "seconds":{"type":"integer","minimum":1,"maximum":7200,"description":"Wall time limit in seconds"},
                "max_hops":{"type":"integer","minimum":0,"maximum":20,"description":"Maximum consultations"},
                "budget":{"type":"number","exclusiveMinimum":0,"description":"Estimated API cost limit"},
                "writer":{"type":"string","enum":["Executor","Specialist"],"description":"Initial write seat"}
            }),
            vec!["text"],
        ),
        _ => (json!({}), vec![]),
    };
    let mut schema = json!({"type":"object","properties":properties,"required":required,"additionalProperties":false});
    if name == "thread_post" {
        schema["allOf"] = json!([
            {"if":{"properties":{"action":{"enum":["post","consult","reply"]}}},"then":{"required":["text"]}},
            {"if":{"required":["action"],"properties":{"action":{"const":"transfer"}}},"then":{"required":["writer"]}},
            {"if":{"required":["action"],"properties":{"action":{"enum":["claim","reply"]}}},"then":{"required":["client","ticket"]}}
        ]);
    }
    schema
}
fn rpc(h: &Hub, v: V) -> Result<V> {
    let p = &v["params"];
    let result = match field(&v, "method") {
        "initialize" => {
            let name = field(&p["clientInfo"], "name");
            if let Ok(mut clients) = h.clients.lock() {
                clients.insert(name.into(), Instant::now());
            }
            json!({"protocolVersion":p["protocolVersion"].as_str().unwrap_or("2025-03-26"),"capabilities":{"tools":{}},"serverInfo":{"name":"libraport","version":"0.5.0"}})
        }
        "ping" => json!({}),
        "tools/list" => {
            json!({"tools":TOOLS.iter().map(|(name,desc)|json!({"name":name,"description":desc,"inputSchema":schema(name)})).collect::<Vec<_>>()})
        }
        "tools/call" => {
            let result = tool(
                h,
                field(p, "name"),
                p.get("arguments").cloned().unwrap_or(json!({})),
            );
            json!({"isError":result.is_err(),"content":[{"type":"text","text":result.map(|v|v.to_string()).unwrap_or_else(|_|"Check arguments, readiness or thread state".into())}]})
        }
        _ => bail!("invalid method"),
    };
    Ok(json!({"jsonrpc":"2.0","id":v["id"],"result":result}))
}
async fn mcp(State(h): State<Hub>, headers: HeaderMap, Json(v): Json<V>) -> Response {
    if !authorized(&headers) {
        return Code::FORBIDDEN.into_response();
    }
    if v["jsonrpc"] != "2.0" || !v["method"].is_string() {
        return Json(
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid request"}}),
        )
        .into_response();
    }
    if v.get("id").is_none() {
        return Code::ACCEPTED.into_response();
    }
    let id = v["id"].clone();
    Json(tokio::task::spawn_blocking(move ||rpc(&h,v)).await.map_err(anyhow::Error::from).and_then(|v|v).unwrap_or_else(
        |_| json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
    ))
    .into_response()
}
async fn events(State(h): State<Hub>, headers: HeaderMap, uri: axum::http::Uri) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    if !authorized(&headers) {
        return Code::FORBIDDEN.into_response();
    }
    let mut stopping = h.stopping.subscribe();
    let mut changes = h.changed.subscribe();
    let thread = uri
        .path()
        .strip_prefix("/api/admin/events/")
        .map(str::to_owned);
    let stream = async_stream::stream! {
        let mut last=0;
        loop {
            if let Some(id)=&thread {
                let rows=h.rooms().ok().and_then(|rooms|rooms.get(id).map(|r|{
                    r.events.iter().filter(|e|e["seq"].as_u64().unwrap_or_default()>last).cloned().collect::<Vec<_>>()
                }));
                let Some(rows)=rows else {break};
                if let Some(row)=rows.last(){
                    last=row["seq"].as_u64().unwrap_or_default();
                    yield Ok::<_,std::convert::Infallible>(Event::default().data(json!(rows).to_string()));
                }
            }
            let change=tokio::select! {
                _=stopping.wait_for(|v|*v)=>break,
                next=changes.recv()=>next
            };
            match change {
                Ok(id) if thread.is_none()=>{
                    let msg=json!({"jsonrpc":"2.0","method":"notifications/libraport/thread_changed","params":{"thread":id}});
                    yield Ok(Event::default().data(msg.to_string()));
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed)=>break,
                _=>{}
            }
        }
    };
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}
pub fn router(h: Hub) -> Router {
    Router::new()
        .route("/v1/chat/completions", post(completion))
        .route("/v1/messages", post(completion))
        .route("/v1/responses", post(completion))
        .route("/v1/embeddings", post(completion))
        .route("/v1/models", get(models))
        .route(
            "/v1/{*unknown}",
            axum::routing::any(|| async { Code::NOT_FOUND }),
        )
        .layer(axum::middleware::from_fn(crate::metrics::trace))
        .route("/metrics", get(crate::metrics::scrape))
        .route("/api/admin/{op}", post(admin))
        .route("/api/admin/events/{id}", get(events))
        .route(
            "/mcp",
            post(mcp)
                .get(events)
                .layer(axum::extract::DefaultBodyLimit::max(codec::FRAME)),
        )
        .layer(axum::extract::DefaultBodyLimit::max(codec::TOTAL))
        .with_state(h)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn chaos_vault() -> Result<()> {
        let h = Hub::new(crate::vault::Vault::open(std::path::Path::new(":memory:"))?)?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = Router::new().route(
            "/models",
            get(|| async { Json(json!({"data":[{"id":"mock"}]})) }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let mut v = json!({"name":"local","kind":"openai","model":"mock","url":format!("http://{addr}"),"key":"dummy-old"});
        operation(&h, "save", v.clone()).await?;
        v["key"] = json!("dummy-new");
        v["url"] = json!(format!("http://{addr}/bad"));
        assert!(operation(&h, "save", v).await.is_err());
        let channels = h.db.channels()?;
        assert_eq!(channels[0].key, "dummy-old");
        assert!(!json!(channels).to_string().contains("dummy"));
        let scoped =
            h.db.issue(&json!({"consumer":"test","models":["safe"],"rpm":1,"daily":0.5}))?;
        let token = field(&scoped, "key");
        assert!(h.db.reserve(token, &json!({"model":"other"})).is_err());
        let ticket = h.db.reserve(token, &json!({"model":"safe"}))?;
        drop(ticket);
        assert!(h.db.reserve(token, &V::Null).is_err());
        assert!(
            h.db.tx(|tx| {
                tx.execute("DELETE FROM events", [])?;
                Ok(())
            })
            .is_err()
        );
        let capped = h.db.issue(&json!({"daily":0.1}))?;
        let mut charge = h.db.reserve(field(&capped, "key"), &V::Null)?;
        {
            let mut stats = charge.stats.lock().unwrap();
            stats.rates.input = 1.;
            stats.usage = json!({"total_tokens":100000});
        }
        charge.finished = true;
        std::thread::spawn(move || drop(charge)).join().unwrap();
        assert!(h.db.reserve(field(&capped, "key"), &V::Null).is_err());
        let k = h.db.issue(&json!({"quota":1}))?;
        let key = field(&k, "key");
        drop(h.db.reserve(key, &V::Null)?);
        assert!(h.db.reserve(key, &V::Null).is_err());
        h.db.lease("test", "one", "Executor")?;
        assert!(h.db.lease("test/subdir", "two", "Specialist").is_err());
        assert!(h.db.lease("test", "two", "Specialist").is_err());
        h.db.lease("test", "one", "Specialist")?;
        assert_eq!(leases(&h)?[0]["writer"], "Specialist");
        h.rooms()?.entry("one".into()).or_default();
        h.emit("one", "Judge", "phase", "Executing")?;
        h.emit("one", "User", "post", "private prompt")?;
        let restored = Hub::new(h.db.clone())?;
        restored.recover()?;
        assert_eq!(restored.list()?[0]["state"], "NeedsHuman");
        assert!(leases(&restored)?.is_empty());
        assert!(
            !tool(&restored, "thread_read", json!({"thread":"one"}))?
                .to_string()
                .contains("private prompt")
        );
        operation(&restored, "clear", json!({"id":"one"})).await?;
        let cleared = Hub::new(h.db.clone())?;
        cleared.recover()?;
        assert_eq!(cleared.list()?, json!([]));
        Ok(())
    }
}

#[tokio::test]
async fn v05_refresh_routes_and_keys() -> Result<()> {
    let h = Hub::new(crate::vault::Vault::open(std::path::Path::new(":memory:"))?)?;
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", socket.local_addr()?);
    let app = Router::new()
        .route(
            "/models",
            get(|| async { Json(json!({"data":[{"id":"mock"}]})) }),
        )
        .route(
            "/chat/completions",
            post(|| async { Json(json!({"choices":[{"message":{"content":"ok"}}]})) }),
        );
    tokio::spawn(async move { axum::serve(socket, app).await });
    let mut first = Vec::new();
    for key in ["first", "rotated"] {
        operation(
            &h,
            "save",
            json!({"kind":"openai","name":"a","model":"mock","url":url,"key":key}),
        )
        .await?;
        assert_eq!(h.db.channels()?[0].key, key);
        if key == "first" {
            first = h.db.channels()?;
        }
    }
    let stale = h
        .pool
        .start(
            &h.http,
            first,
            json!({"messages":[]}),
            transport::Protocol::Chat,
            transport::Stats::default(),
        )
        .await;
    assert!(matches!(stale, Err(503)));
    assert!(h.pool.health()["a"].is_null());
    let retained = h.db.channels()?;
    operation(
        &h,
        "save",
        json!({"kind":"openai","name":"a","model":"mock","url":url}),
    )
    .await?;
    assert!(
        h.pool
            .start(
                &h.http,
                retained,
                json!({"messages":[]}),
                transport::Protocol::Chat,
                transport::Stats::default()
            )
            .await
            .is_ok()
    );

    operation(
        &h,
        "alias",
        json!({"id":"group","chain":["a"],"strategy":"lowest_cost"}),
    )
    .await?;
    operation(
        &h,
        "alias",
        json!({"id":"libraport/auto","strategy":"lowest_ttft"}),
    )
    .await?;
    let state = operation(&h, "state", json!({})).await?;
    assert_eq!(state["auto_strategy"], "lowest_ttft");
    assert_eq!(state["aliases"][0]["strategy"], "lowest_cost");
    assert!(!state.to_string().contains("rotated"));
    let issued = h.db.issue(&json!({}))?;
    let key = field(&issued, "key");
    operation(&h, "sample", json!({"id":issued["id"],"seconds":60})).await?;
    let ticket = h.db.reserve(key, &json!({"model":"group"}))?;
    assert_eq!(h.db.rows("SELECT prompt FROM samples")?.len(), 1);
    operation(&h, "revoke", issued.clone()).await?;
    assert!(h.db.reserve(key, &V::Null).is_err());
    drop(ticket);
    assert!(h.db.rows("SELECT prompt FROM samples")?.is_empty());
    operation(&h, "delete", json!({"id":"a"})).await?;
    assert!(h.db.channels()?.is_empty());
    assert!(h.db.chain("alias:group").is_err());
    assert!(!h.db.routes()?.strategies.contains_key("alias:group"));
    Ok(())
}
