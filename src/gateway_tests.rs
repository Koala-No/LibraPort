use crate::{
    ingress,
    room::{Hub, field},
    vault::Vault,
};
use anyhow::{Context, Result, ensure};
use axum::{Json, Router, routing::post};
use serde_json::{Value as V, json};
use std::path::Path;

async fn serve(router: Router) -> Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(format!("http://{address}"))
}

async fn chaos_chat(Json(body): Json<V>) -> axum::response::Response {
    use axum::response::IntoResponse;
    if body["model"] != "ep-mock" {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    if body["max_tokens"] == 1 {
        return Json(json!({"choices":[{"message":{"content":"O"}}]})).into_response();
    }
    assert_eq!(
        body["messages"][0]["content"][1]["image_url"]["url"],
        "data:image/png;base64,YQ=="
    );
    assert_eq!(body["tool_choice"]["function"]["name"], "inspect");
    assert_eq!(body["tools"][0]["function"]["parameters"]["type"], "object");
    let mut call = json!({"type":"function","id":"call_1","function":{"name":"inspect","arguments":"{\"n\":1}"}});
    if body["stream"] != true {
        return Json(json!({"choices":[{"message":{"tool_calls":[call]}}]})).into_response();
    }
    call["index"] = json!(0);
    call["function"]["arguments"] = json!("{\"n\":");
    let mut frames = String::new();
    for chunk in [call, json!({"index":0,"function":{"arguments":"1}"}})] {
        let frame = json!({"choices":[{"delta":{"tool_calls":[chunk]}}]});
        frames.push_str(&format!("data: {frame}\n\n"));
    }
    frames.push_str("data: [DONE]\n\n");
    frames.into_response()
}

#[tokio::test]
async fn chaos_protocols() -> Result<()> {
    // No /models route: the probe must verify the deployment directly.
    let upstream = serve(Router::new().route("/chat/completions", post(chaos_chat))).await?;
    let hub = Hub::new(Vault::open(Path::new(":memory:"))?)?;
    let mut channel = crate::transport::Channel {
        kind: "openai".into(),
        name: "mock".into(),
        url: upstream,
        model: "ep-mock".into(),
        key: "dummy".into(),
        ..Default::default()
    };
    crate::transport::probe(&hub.http, &mut channel).await?;
    hub.db.save(&channel)?;
    let key = hub.db.issue(&json!({"models":["ep-mock"],"quota":2}))?;
    let client = hub.http.clone();
    let base = serve(ingress::router(hub)).await?;
    let messages = json!({"model":"ep-mock","messages":[{"role":"user","content":[{"type":"text","text":"test"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"YQ=="}}]}],"tools":[{"name":"inspect","input_schema":{"type":"object"}}],"tool_choice":{"type":"tool","name":"inspect"}});
    let reply: V = client
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", field(&key, "key"))
        .json(&messages)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(
        reply["content"][0],
        json!({"type":"tool_use","id":"call_1","name":"inspect","input":{"n":1}})
    );
    let responses = json!({"model":"ep-mock","stream":true,"input":[{"role":"user","content":[{"type":"input_text","text":"test"},{"type":"input_image","image_url":"data:image/png;base64,YQ=="}]}],"tools":[{"type":"function","name":"inspect","parameters":{"type":"object"}}],"tool_choice":{"type":"function","name":"inspect"}});
    let sse = client
        .post(format!("{base}/v1/responses"))
        .bearer_auth(field(&key, "key"))
        .json(&responses)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    ensure!(
        sse.contains("event: response.function_call_arguments.delta"),
        "missing delta"
    );
    let last: V = serde_json::from_str(
        sse.lines()
            .filter_map(|s| s.strip_prefix("data: "))
            .next_back()
            .context("empty stream")?,
    )?;
    assert_eq!(last["type"], "response.completed");
    assert_eq!(last["response"]["output"][0]["arguments"], "{\"n\":1}");
    Ok(())
}

#[test]
fn v03_budget() -> Result<()> {
    let db = Vault::open(Path::new(":memory:"))?;
    let key = db.issue(&json!({"daily":0.0085,"quota":5}))?;
    let channel: crate::transport::Channel = serde_json::from_value(
        json!({"price":1,"output_price":2,"cached_input_price":0.25,"reasoning_price":4}),
    )?;
    let reserve = || {
        db.reserve_request(
            field(&key, "key"),
            &json!({"model":"mock","max_tokens":1000}),
            crate::vault::id()?,
            "/v1/messages",
            std::slice::from_ref(&channel),
        )
    };
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(reserve);
        let second = reserve();
        (first.join().unwrap(), second)
    });
    let mut first = first?;
    let second = second?;
    assert!(reserve().is_err());
    {
        let mut stats = first.stats.lock().unwrap();
        stats.rates = channel.rates();
        stats.usage = json!({"prompt_tokens":100,"completion_tokens":50,"prompt_tokens_details":{"cached_tokens":40},"completion_tokens_details":{"reasoning_tokens":10}});
        stats.status = 200;
    }
    first.finished = true;
    drop(first);
    let rows = db.rows("SELECT details FROM ledger WHERE details->>'status'=200")?;
    assert_eq!(rows[0]["billing"]["tokens"], json!([60, 40, 40, 10]));
    assert!((rows[0]["cost"].as_f64().context("cost")? - 0.00019).abs() < 1e-12);
    let third = reserve()?;
    drop((second, third));
    assert!(
        db.rows("SELECT details FROM ledger WHERE details->>'reserved' IS NOT NULL")?
            .is_empty()
    );
    let old: crate::transport::Channel = serde_json::from_value(json!({"price":2}))?;
    assert_eq!(
        crate::vault::breakdown(&json!({"total_tokens":500000}), old.rates())["total"],
        1.
    );
    Ok(())
}

#[tokio::test]
async fn v03_trace_schema_and_repair() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let upstream = serve(Router::new().route(
        "/chat/completions",
        post(move |Json(body): Json<V>| {
            let index = count.fetch_add(1, Ordering::Relaxed);
            async move {
                let answer = if index == 0 {
                    "broken"
                } else {
                    assert!(field(&body["messages"][0], "content").contains("Repair only"));
                    "Result: ```json\n{\"answer\":\"ok\"}\n```"
                };
                format!(
                    "data: {}\n\ndata: [DONE]\n\n",
                    json!({"choices":[{"delta":{"content":answer}}]})
                )
            }
        }),
    ))
    .await?;
    let hub = Hub::new(Vault::open(Path::new(":memory:"))?)?;
    hub.db.save(&crate::transport::Channel {
        name: "local".into(),
        kind: "openai".into(),
        url: upstream,
        model: "mock".into(),
        key: "dummy".into(),
        output_price: Some(10_000.),
        ..Default::default()
    })?;
    hub.db.change(|tx| {
        tx.execute("INSERT INTO bindings VALUES('Judge','[\"local\"]')", [])?;
        Ok(())
    })?;
    let client = hub.http.clone();
    let base = serve(ingress::router(hub.clone())).await?;
    let key = hub.db.issue(&json!({}))?;
    let response = client
        .get(format!("{base}/v1/models"))
        .bearer_auth(field(&key, "key"))
        .send()
        .await?
        .error_for_status()?;
    let id = response.headers()["x-libraport-request-id"]
        .to_str()?
        .to_owned();
    let rejected = client.get(format!("{base}/v1/models")).send().await?;
    assert_eq!(rejected.status(), 401);
    assert_ne!(rejected.headers()["x-libraport-request-id"], id);
    let rpc = |method: &str, params: V| {
        client
            .post(format!("{base}/mcp"))
            .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
    };
    let list: V = rpc("tools/list", json!({})).send().await?.json().await?;
    let tools = list["result"]["tools"].as_array().context("tools")?;
    assert_eq!(tools.len(), 7);
    for tool in tools {
        let schema = &tool["inputSchema"];
        let (size, required) = match field(tool, "name") {
            "thread_read" => (1, json!(["thread"])),
            "thread_post" => {
                assert_eq!(schema["allOf"].as_array().unwrap().len(), 3);
                (6, json!(["thread"]))
            }
            "dispatch_task" => (7, json!(["text"])),
            "consult_specialist" => (2, json!(["thread", "text"])),
            "thread_list" | "lease_status" | "pending_consultations" => (0, json!([])),
            _ => panic!("unexpected tool"),
        };
        let fields = schema["properties"].as_object().unwrap();
        assert_eq!(fields.len(), size);
        assert!(
            fields
                .values()
                .all(|v| v["type"].is_string() && v["description"].is_string())
        );
        assert_eq!(schema["required"], required);
        assert_eq!(schema["additionalProperties"], false);
    }
    let result: V = rpc(
        "tools/call",
        json!({"name":"dispatch_task","arguments":{"text":"hello"}}),
    )
    .send()
    .await?
    .json()
    .await?;
    assert_eq!(result["result"]["isError"], false);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !hub
            .rooms()
            .unwrap()
            .values()
            .any(|room| room.state == "Done")
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await?;
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    assert!(
        hub.db
            .rows("SELECT details FROM ledger WHERE details->>'status'=200")?
            .iter()
            .any(|v| v["request_id"] == id)
    );
    let metrics = format!("{base}/metrics");
    assert_eq!(
        client
            .get(&metrics)
            .header("origin", "https://invalid.example")
            .send()
            .await?
            .status(),
        403
    );
    let text = client
        .get(metrics)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    assert!(
        text.contains("endpoint=\"/v1/models\",status=\"200\"")
            && text.contains("libraport_circuit_state")
            && text.contains("libraport_active_sse 0")
    );
    Ok(())
}

#[test]
fn v05_quota_flush_restart() -> Result<()> {
    let dir = std::env::temp_dir().join(crate::vault::id()?);
    std::fs::create_dir(&dir)?;
    let path = dir.join("test.db");
    let db = Vault::open(&path)?;
    let tiny = db.issue(&json!({}))?;
    db.tx(|tx| {
        tx.execute("UPDATE policies SET daily=1e-12", [])?;
        tx.execute_batch(
            "DROP TRIGGER remove_strategy; DROP TABLE strategies; PRAGMA user_version=3;",
        )?;
        Ok(())
    })?;
    drop(db);
    let db = Vault::open(&path)?;
    db.tx(|tx| {
        assert_eq!(
            tx.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?,
            4
        );
        Ok(())
    })?;
    assert!(db.reserve(field(&tiny, "key"), &V::Null).is_err());
    let mut keys = Vec::new();
    for policy in [
        json!({"quota":4}),
        json!({"rpm":4}),
        json!({"daily":0.0045}),
    ] {
        let issued = db.issue(&policy)?;
        let key = field(&issued, "key").to_owned();
        let channel = crate::transport::Channel {
            output_price: Some(1.),
            ..Default::default()
        };
        let reserve = || {
            db.reserve_request(
                &key,
                &json!({"max_tokens":1000}),
                crate::vault::id()?,
                "/v1/chat/completions",
                std::slice::from_ref(&channel),
            )
        };
        let mut tickets = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..16).map(|_| scope.spawn(reserve)).collect();
            jobs.into_iter()
                .filter_map(|job| job.join().unwrap().ok())
                .collect::<Vec<_>>()
        });
        assert_eq!(tickets.len(), 4);
        for ticket in &mut tickets {
            let mut stats = ticket.stats.lock().unwrap();
            stats.rates = channel.rates();
            stats.usage = json!({"completion_tokens":1000});
            stats.status = 200;
            ticket.finished = true;
        }
        drop(tickets);
        assert!(reserve().is_err());
        keys.push(key);
    }
    db.flush()?;
    assert_eq!(
        db.rows("SELECT details FROM ledger WHERE details->>'status'=200")?
            .len(),
        12
    );
    db.tx(|tx|{
        tx.execute("INSERT INTO ledger VALUES('interrupted','other',unixepoch(),json_object('reserved',0.2))",[])?;
        Ok(())
    })?;
    drop(db);
    let hub = Hub::new(Vault::open(&path)?)?;
    hub.recover()?;
    for key in keys {
        assert!(
            hub.db
                .reserve_request(
                    &key,
                    &json!({"max_tokens":1000}),
                    crate::vault::id()?,
                    "/v1/chat/completions",
                    &[crate::transport::Channel {
                        output_price: Some(1.),
                        ..Default::default()
                    }]
                )
                .is_err()
        );
    }
    assert_eq!(
        hub.db
            .rows("SELECT details FROM ledger WHERE id='interrupted'")?[0]["status"],
        499
    );
    assert_eq!(
        hub.db
            .rows("SELECT meta FROM events WHERE meta->>'kind'='billing' AND meta->>'owner' IS NOT NULL")?
            .len(),
        26
    );
    drop(hub);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
