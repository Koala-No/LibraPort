use crate::{
    ingress::authorized,
    room::{Hub, field},
    vault,
};
use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::{
    fmt::Write,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

pub struct Active(Arc<AtomicUsize>);
impl Active {
    pub fn new(count: Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::Relaxed);
        Self(count)
    }
}
impl Drop for Active {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub async fn trace(
    State(h): State<Hub>,
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let id = vault::id().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let header =
        axum::http::HeaderValue::from_str(&id).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    request
        .headers_mut()
        .insert("x-libraport-request-id", header.clone());
    let endpoint = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|path| path.as_str().to_owned())
        .unwrap_or_else(|| "/v1/unknown".into());
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("x-libraport-request-id", header);
    if !response.status().is_success() {
        // Extractor and policy failures have no Ticket. Do not replace an upstream attempt.
        let details =
            json!({"request_id":id,"endpoint":endpoint,"status":response.status().as_u16()});
        if h.db
            .run(move |db| {
                db.tx(|tx| {
                    tx.execute(
                        "INSERT OR IGNORE INTO ledger VALUES(?,NULL,unixepoch(),?)",
                        [id, details.to_string()],
                    )?;
                    Ok(())
                })
            })
            .await
            .is_err()
        {
            eprintln!("request accounting failed")
        }
    }
    Ok(response)
}
fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}
pub async fn scrape(State(h): State<Hub>, headers: HeaderMap) -> Result<Response, StatusCode> {
    if !authorized(&headers) {
        return Err(StatusCode::FORBIDDEN);
    }
    let active = h.active.load(Ordering::Relaxed);
    let pool = h.pool.clone();
    let text=h.db.run(move|db|{
        let mut out=String::from("# TYPE libraport_requests_total counter\n");
        let rows=db.rows("SELECT json_object('endpoint',coalesce(details->>'endpoint','legacy'),'status',details->>'status','channel',coalesce(details->>'channel',''),'count',count(*),'cost',sum(coalesce(details->>'cost',0)),'hops',sum(coalesce(details->>'hops',0)),
        'tokens',sum(coalesce(details->>'$.billing.tokens[0]',0)+coalesce(details->>'$.billing.tokens[1]',0)+coalesce(details->>'$.billing.tokens[2]',0)+coalesce(details->>'$.billing.tokens[3]',0)))
        FROM ledger WHERE details->>'status' IS NOT NULL GROUP BY details->>'endpoint',details->>'status',details->>'channel'")?;
        let (mut cost,mut tokens,mut hops)=(0.,0u128,0u128);
        for row in rows{
            writeln!(out,"libraport_requests_total{{endpoint=\"{}\",status=\"{}\",channel=\"{}\"}} {}",escape(field(&row,"endpoint")),row["status"],escape(field(&row,"channel")),row["count"])?;
            cost+=row["cost"].as_f64().unwrap_or_default();
            tokens+=u128::from(row["tokens"].as_u64().unwrap_or_default());
            hops+=u128::from(row["hops"].as_u64().unwrap_or_default());
        }
        let leases:i64=db.tx(|tx|Ok(tx.query_row("SELECT count(*) FROM leases",[],|r|r.get(0))?))?;
        for (key,kind,value) in [("failovers_total","counter",hops.to_string()),("tokens_total","counter",tokens.to_string()),("estimated_cost_total","counter",cost.to_string()),("active_sse","gauge",active.to_string()),("active_leases","gauge",leases.to_string())]{
            writeln!(out,"# TYPE libraport_{key} {kind}\nlibraport_{key} {value}")?;
        }
        let health=pool.health();
        let channels=db.rows("SELECT config FROM channels")?;
        out.push_str("# TYPE libraport_ttft_ms gauge\n");
        for c in &channels{
            let name=field(c,"name");
            writeln!(out,"libraport_ttft_ms{{channel=\"{}\"}} {}",escape(name),health[name]["ttft_ms"].as_f64().unwrap_or_default())?;
        }
        out.push_str("# TYPE libraport_circuit_state gauge\n");
        for c in channels{
            let name=field(&c,"name");
            let current=health[name]["state"].as_str().unwrap_or("healthy");
            for state in ["healthy","cooling","half_open"]{
                writeln!(out,"libraport_circuit_state{{channel=\"{}\",state=\"{state}\"}} {}",escape(name),u8::from(current==state))?;
            }
        }
        Ok(out)
    }).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok((
        [("content-type", "text/plain; version=0.0.4; charset=utf-8")],
        text,
    )
        .into_response())
}
