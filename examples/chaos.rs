use axum::{
    Json, Router,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use serde_json::{Value, json};
async fn chat(Json(v): Json<Value>) -> impl IntoResponse {
    let text = v["messages"][0]["content"].as_str().unwrap_or_default();
    let answer = if text.starts_with("For a simple") {
        r#"{"plan":true}"#
    } else if text.starts_with("Review evidence") {
        r#"{"passed":true,"summary":"模拟验收通过"}"#
    } else if text.starts_with("Return a compact") {
        r#"{"steps":["检查响应"],"acceptance":"返回 200"}"#
    } else if text.starts_with("Read only") {
        "先核对模型路由，再验证响应。"
    } else {
        "模拟上游已返回 200。"
    };
    if v["stream"] != true {
        return Json(json!({"choices":[{"message":{"content":answer}}]})).into_response();
    }
    let answer = answer.to_owned();
    let data = async_stream::stream! {for ch in answer.chars(){tokio::time::sleep(std::time::Duration::from_millis(55)).await;yield Ok::<_,std::convert::Infallible>(format!("data: {}\n\n",json!({"choices":[{"delta":{"content":ch.to_string()}}]})));}yield Ok("data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":16,\"prompt_tokens_details\":{\"cached_tokens\":4},\"completion_tokens_details\":{\"reasoning_tokens\":6},\"total_tokens\":28}}\n\ndata: [DONE]\n\n".into());};
    (
        [("content-type", "text/event-stream")],
        axum::body::Body::from_stream(data),
    )
        .into_response()
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let app = Router::new()
        .route(
            "/v1/models",
            get(|| async { Json(json!({"data":[{"id":"mock"}]})) }),
        )
        .route("/v1/chat/completions", post(chat))
        .route(
            "/v1/embeddings",
            post(|| async { Json(json!({"data":[{"embedding":[0.1,0.2]}]})) }),
        )
        .route(
            "/bad/models",
            get(|| async { StatusCode::SERVICE_UNAVAILABLE }),
        );
    axum::serve(tokio::net::TcpListener::bind("127.0.0.1:18789").await?, app).await?;
    Ok(())
}
