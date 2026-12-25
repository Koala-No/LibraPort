use anyhow::{Result, bail, ensure};
use serde_json::{Value as V, json};
pub const FRAME: usize = 512 * 1024;
pub const TOTAL: usize = 16 * 1024 * 1024;
pub fn clip(s: &str, n: usize) -> &str {
    &s[..s.floor_char_boundary(n.min(s.len()))]
}
#[derive(Default)]
pub struct Lines {
    buf: Vec<u8>,
    total: usize,
}
impl Lines {
    pub fn feed(&mut self, data: &[u8]) -> Result<Vec<String>> {
        self.total += data.len();
        ensure!(self.total <= TOTAL, "output limit");
        let mut out = vec![];
        for part in data.split_inclusive(|b| *b == 10) {
            ensure!(self.buf.len() + part.len() <= FRAME, "frame limit");
            self.buf.extend(part);
            if part.ends_with(b"\n") {
                let line = String::from_utf8(std::mem::take(&mut self.buf))?;
                out.push(line.trim_end().to_owned());
            }
        }
        Ok(out)
    }
    pub fn complete(&self) -> bool {
        self.buf.is_empty()
    }
}
pub async fn rpc_frame(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
) -> Result<Option<(String, bool)>> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    let mut remaining = FRAME;
    let mut length = None;
    loop {
        let mut line = String::new();
        let n = (&mut *reader)
            .take(remaining as u64 + 1)
            .read_line(&mut line)
            .await?;
        ensure!(n <= remaining, "RPC frame limit");
        remaining -= n;
        if n == 0 {
            ensure!(length.is_none(), "truncated headers");
            return Ok(None);
        }
        let text = line.trim().trim_start_matches('\u{feff}').trim();
        if text.is_empty() {
            if let Some(size) = length {
                let mut body = vec![0; size];
                reader.read_exact(&mut body).await?;
                return Ok(Some((
                    String::from_utf8(body)?
                        .trim_start_matches('\u{feff}')
                        .to_owned(),
                    true,
                )));
            }
            continue;
        }
        if let Some((name, value)) = text.split_once(':') {
            if name.eq_ignore_ascii_case("Content-Length") {
                let size = value.trim().parse::<usize>()?;
                ensure!(
                    length.is_none() && (1..=FRAME).contains(&size),
                    "invalid length"
                );
                length = Some(size);
                continue;
            }
            if name.eq_ignore_ascii_case("Content-Type") {
                continue;
            }
        }
        ensure!(length.is_none(), "invalid header");
        return Ok(Some((text.to_owned(), false)));
    }
}
pub fn dialect(mut v: V, url: &str, model: &str, anthropic: bool) -> Result<V> {
    let obj = v
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("invalid payload"))?;
    obj.insert("model".into(), json!(model));
    let modern = !anthropic
        && (model.starts_with("gpt-5")
            || matches!(model.as_bytes(), [b'o', b'1'..=b'9', ..])
            || url.contains("volces.com/")
            || url.contains("volcengine.com/"));
    let (keep, remove) = if modern {
        ("max_completion_tokens", "max_tokens")
    } else {
        ("max_tokens", "max_completion_tokens")
    };
    if let Some(limit) = obj.remove(remove) {
        obj.entry(keep).or_insert(limit);
    }
    if !url.contains("api.openai.com/") {
        obj.remove("prompt_cache_key");
    }
    let search = obj.remove("web_search_options").is_some()
        || obj.get("enable_search") == Some(&V::Bool(true));
    obj.remove("enable_search");
    if search {
        if url.contains("openrouter.ai/") {
            v["plugins"] = json!([{"id":"web"}]);
        } else if url.contains("aliyuncs.com/") && model.starts_with("qwen") {
            v["enable_search"] = json!(true);
        } else if url.contains("bigmodel.cn/")
            || url.contains("volces.com/")
            || model == "deepseek-flash"
        {
            v["tools"] = json!([{"type":"web_search","web_search":{"enable":true}}]);
        } else if url.contains("api.openai.com/") {
            v["web_search_options"] = json!({});
        }
    }
    if anthropic {
        return crate::wire::anthropic(&v);
    }
    Ok(v)
}
#[derive(Default)]
pub struct Codec {
    tools: usize,
    pending: String,
    thinking: bool,
    pub usage: V,
    pub done: bool,
}
impl Codec {
    fn split(&mut self, s: &str, flush: bool) -> (String, String) {
        let (mut answer, mut thought) = (String::new(), String::new());
        self.pending.push_str(s);
        loop {
            let tags = if self.thinking {
                ["</think>", "</thinking>"]
            } else {
                ["<think>", "<thinking>"]
            };
            let dst = if self.thinking {
                &mut thought
            } else {
                &mut answer
            };
            if let Some((i, tag)) = tags
                .into_iter()
                .filter_map(|tag| self.pending.find(tag).map(|i| (i, tag)))
                .min()
            {
                dst.push_str(&self.pending[..i]);
                self.pending.drain(..i + tag.len());
                self.thinking = !self.thinking;
            } else {
                let keep = if flush {
                    0
                } else {
                    tags.into_iter()
                        .map(|tag| {
                            (1..tag.len())
                                .rev()
                                .find(|n| self.pending.ends_with(&tag[..*n]))
                                .unwrap_or(0)
                        })
                        .max()
                        .unwrap_or(0)
                };
                dst.extend(self.pending.drain(..self.pending.len() - keep));
                break;
            }
        }
        (answer, thought)
    }
    pub fn normalize(&mut self, mut v: V, stream: bool, anth: bool) -> Result<V> {
        ensure!(
            v.is_object() && v.get("error").is_none(),
            "invalid upstream frame"
        );
        let usage = if v["message"]["usage"].is_object() {
            &v["message"]["usage"]
        } else {
            &v["usage"]
        };
        if let Some(map) = usage.as_object() {
            for (k, val) in map {
                self.usage[k] = val.clone();
            }
        }
        let key = if stream { "delta" } else { "message" };
        if anth {
            v = crate::wire::chat(&v, stream, &self.usage, &mut self.tools)?;
        }
        let end = !stream || !v["choices"][0]["finish_reason"].is_null();
        if let Some(msg) = v
            .get_mut("choices")
            .and_then(|a| a.get_mut(0))
            .and_then(|c| c.get_mut(key))
            .filter(|x| x.is_object())
        {
            if msg["content"].is_string() || end && !self.pending.is_empty() {
                let (answer, thought) =
                    self.split(msg["content"].as_str().unwrap_or_default(), end);
                msg["content"] = json!(answer);
                if !thought.is_empty() {
                    msg["reasoning_content"] = json!(format!(
                        "{}{thought}",
                        msg["reasoning_content"].as_str().unwrap_or_default()
                    ));
                }
            }
        }
        Ok(v)
    }
    pub fn sse(&mut self, line: &str, anth: bool) -> Result<Option<String>> {
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            return Ok(None);
        };
        if data == "[DONE]" {
            self.done = true;
        } else {
            let v: V = serde_json::from_str(data)?;
            if v["type"] == "message_stop" {
                self.done = true;
            } else {
                let frame = self.normalize(v, true, anth)?;
                return Ok(Some(format!("data: {frame}\n\n")));
            }
        }
        if !self.pending.is_empty() {
            bail!("truncated tag")
        };
        Ok(Some("data: [DONE]\n\n".into()))
    }
}
pub fn agent(line: &str) -> Result<V> {
    let v: V = serde_json::from_str(line)?;
    ensure!(v.is_object(), "bad event");
    let kind = v["type"].as_str().unwrap_or_default();
    let item = &v["item"];
    let command = kind == "tool_result"
        || item["type"] == "command_execution"
        || v["message"]["content"][0]["type"] == "tool_result";
    let failed = v["is_error"] == true
        || v["message"]["content"][0]["is_error"] == true
        || v["status"] == "error"
        || item["exit_code"].as_i64().is_some_and(|n| n != 0)
        || kind == "turn.failed";
    let text = [
        &item["text"],
        &v["delta"]["text"],
        &v["event"]["delta"]["text"],
        &v["message"]["content"][0]["text"],
        &v["message"]["content"][0]["content"],
        &v["output"],
        &v["content"],
        &v["result"],
        &item["aggregated_output"],
        &v["error"]["message"],
    ]
    .into_iter()
    .find_map(V::as_str)
    .unwrap_or_default();
    Ok(
        json!({"kind":kind,"command":command,"failed":failed,"text":clip(text,16384),"session":v.get("session_id").or(v.get("thread_id"))}),
    )
}
pub fn brief(goal: &str, work: &str, diff: &str, question: &str) -> V {
    json!({
        "goal":clip(goal,3000),
        "error_signature_and_excerpt":clip(question,1000),
        "git_diff_summary_and_hunks":clip(diff,3000),
        "tried_hypotheses":clip(work,2500),
        "specific_question":if question.is_empty(){"Identify the root cause and propose a minimal patch."}else{clip(question,500)}
    })
}
#[test]
fn chaos_fragment() {
    let mut lines = Lines::default();
    let mut c = Codec::default();
    let mut out = String::new();
    for part in ["<thi", "nk>思考</thi", "nk>答"] {
        let frame = format!(
            "data: {}\n",
            json!({"choices":[{"delta":{"content":part}}]})
        );
        for b in frame.bytes() {
            for line in lines.feed(&[b]).unwrap() {
                out += &c.sse(&line, false).unwrap().unwrap();
            }
        }
    }
    assert!(out.contains("reasoning_content") && out.contains("思考") && out.contains("答"));
    assert!(c.sse("data: {", false).is_err());
    assert!(agent("[").is_err());
    let mut decoder = Codec::default();
    for part in ["<think", "ing>秘密</thin", "king>文本"] {
        let v = decoder
            .normalize(
                json!({"choices":[{"delta":{"content":part,"reasoning_content":"R"}}]}),
                true,
                false,
            )
            .unwrap();
        assert!(
            !v["choices"][0]["delta"]["content"]
                .to_string()
                .contains("秘密")
        );
    }
}
