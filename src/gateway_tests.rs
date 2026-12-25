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
