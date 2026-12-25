//! Adapt Messages and Responses at the boundary. Chat is the internal format.
use crate::room::field;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as V, json};

fn parts(v: &V) -> Result<Vec<V>> {
    if let Some(s) = v.as_str() {
        return Ok(vec![json!({"type":"text","text":s})]);
    }
    if v.is_null() {
        return Ok(vec![]);
    }
    v.as_array()
        .context("content")?
        .iter()
        .map(|p| {
            Ok(match field(p, "type") {
                "text" | "input_text" | "output_text" => {
                    json!({"type":"text","text":p["text"].as_str().context("text")?})
                }
                "image_url" => p.clone(),
                "input_image" => {
                    let mut image = json!({"url":p["image_url"].as_str().context("image URL")?});
                    if p.get("detail").is_some() {
                        image["detail"] = p["detail"].clone()
                    }
                    json!({"type":"image_url","image_url":image})
                }
                "image" => {
                    let src = &p["source"];
                    let url = match field(src, "type") {
                        "base64" => format!(
                            "data:{};base64,{}",
                            src["media_type"].as_str().context("media")?,
                            src["data"].as_str().context("data")?
                        ),
                        "url" => src["url"].as_str().context("url")?.to_owned(),
                        _ => bail!("image source"),
                    };
                    json!({"type":"image_url","image_url":{"url":url}})
                }
                _ => bail!("unsupported content"),
            })
        })
        .collect()
}
fn anthropic_parts(v: &V) -> Result<Vec<V>> {
    let mut blocks = parts(v)?;
    for block in &mut blocks {
        if block["type"] == "image_url" {
            let url = block["image_url"]["url"].as_str().context("image")?;
            let source = if let Some(data) = url.strip_prefix("data:") {
                let (mime, payload) = data.split_once(";base64,").context("image encoding")?;
                ensure!(
                    mime.starts_with("image/") && !payload.is_empty(),
                    "invalid image"
                );
                json!({"type":"base64","media_type":mime,"data":payload})
            } else {
                json!({"type":"url","url":url})
            };
            *block = json!({"type":"image","source":source});
        }
    }
    Ok(blocks)
}
fn function(id: &V, name: &V, args: &V) -> V {
    json!({"id":id,"type":"function","function":{"name":name,"arguments":args}})
}
fn messages_from_blocks(m: &V) -> Result<Vec<V>> {
    if m["content"].is_string() {
        return Ok(vec![m.clone()]);
    }
    let mut out = vec![];
    let mut content = vec![];
    let mut calls = vec![];
    for b in m["content"].as_array().context("blocks")? {
        match field(b, "type") {
            "tool_use" => calls.push(function(
                &b["id"],
                &b["name"],
                &json!(b["input"].to_string()),
            )),
            "tool_result" => {
                let value = if b["content"].is_string() {
                    b["content"].clone()
                } else {
                    json!(parts(&b["content"])?)
                };
                out.push(json!({"role":"tool","tool_call_id":b["tool_use_id"],"content":value}));
            }
            "thinking" | "redacted_thinking" => (),
            _ => content.push(b.clone()),
        }
    }
    if !content.is_empty() || !calls.is_empty() {
        let mut msg = json!({"role":m["role"],"content":parts(&V::Array(content))?});
        if !calls.is_empty() {
            msg["tool_calls"] = V::Array(calls)
        }
        out.push(msg);
    }
    Ok(out)
}
fn copy_fields(src: &V, dst: &mut V, names: &[&str]) {
    for &k in names {
        if let Some(value) = src.get(k) {
            dst[k] = value.clone()
        }
    }
}
pub fn request(v: &V, anth: bool) -> Result<V> {
    let mut messages = vec![];
    let mut body = json!({});
    copy_fields(
        v,
        &mut body,
        &[
            "model",
            "stream",
            "temperature",
            "top_p",
            "max_tokens",
            "parallel_tool_calls",
        ],
    );
    if v["stream"] == true {
        body["stream_options"] = json!({"include_usage":true})
    }
    if anth {
        if let Some(system) = v.get("system") {
            messages.push(json!({"role":"system","content":parts(system)?}))
        }
        for m in v["messages"].as_array().context("messages")? {
            messages.extend(messages_from_blocks(m)?)
        }
        if let Some(stop) = v.get("stop_sequences") {
            body["stop"] = stop.clone()
        }
    } else {
        if let Some(s) = v["instructions"].as_str() {
            messages.push(json!({"role":"system","content":s}))
        }
        if let Some(max) = v.get("max_output_tokens") {
            body["max_tokens"] = max.clone()
        }
        if let Some(s) = v["input"].as_str() {
            messages.push(json!({"role":"user","content":s}))
        } else {
            for item in v["input"].as_array().context("input")? {
                match field(item, "type") {
                    "function_call" => {
                        let call = function(&item["call_id"], &item["name"], &item["arguments"]);
                        if let Some(calls) = messages
                            .last_mut()
                            .and_then(|m| m.get_mut("tool_calls"))
                            .and_then(V::as_array_mut)
                        {
                            calls.push(call)
                        } else {
                            messages.push(json!({"role":"assistant","tool_calls":[call]}))
                        }
                    }
                    "function_call_output" => {
                        let value = if item["output"].is_array() {
                            json!(parts(&item["output"])?)
                        } else {
                            item["output"].clone()
                        };
                        messages.push(
                            json!({"role":"tool","tool_call_id":item["call_id"],"content":value}),
                        )
                    }
                    "reasoning" => (),
                    "message" | "" => messages
                        .push(json!({"role":item["role"],"content":parts(&item["content"]) ?})),
                    _ => bail!("unsupported input"),
                }
            }
        }
    }
    body["messages"] = V::Array(messages);
    if let Some(tools) = v["tools"].as_array() {
        let mut functions = vec![];
        for t in tools {
            ensure!(anth || t["type"] == "function", "unsupported tool");
            let mut f =
                json!({"name":t["name"],"parameters":t[if anth{"input_schema"}else{"parameters"}]});
            copy_fields(t, &mut f, &["description", "strict"]);
            functions.push(json!({"type":"function","function":f}));
        }
        body["tools"] = V::Array(functions);
    }
    if let Some(c) = v.get("tool_choice") {
        body["tool_choice"] = match field(c, "type") {
            "tool" | "function" => json!({"type":"function","function":{"name":c["name"]}}),
            "any" => json!("required"),
            "auto" | "none" => c["type"].clone(),
            _ => c.clone(),
        };
        if let Some(disable) = c["disable_parallel_tool_use"].as_bool() {
            body["parallel_tool_calls"] = json!(!disable)
        }
    }
    Ok(body)
}
pub fn anthropic(v: &V) -> Result<V> {
    let mut messages = vec![];
    let mut system = vec![];
    for m in v["messages"].as_array().context("messages")? {
        let mut content = anthropic_parts(&m["content"])?;
        match field(m,"role") {
            "system"|"developer"=>system.extend(content),
            "tool"=>messages.push(json!({"role":"user","content":[{"type":"tool_result","tool_use_id":m["tool_call_id"],"content":content}]})),
            "user"|"assistant"=>{
                for call in m["tool_calls"].as_array().into_iter().flatten(){
                    let f=&call["function"];let input:V=serde_json::from_str(field(f,"arguments"))?;
                    content.push(json!({"type":"tool_use","id":call["id"],"name":f["name"],"input":input}));
                }
                messages.push(json!({"role":m["role"],"content":content}));
            },_=>bail!("invalid role")
        }
    }
    let mut body = json!({"model":v["model"],"messages":messages,"max_tokens":v["max_tokens"].as_u64().unwrap_or(4096),"stream":v["stream"]==true});
    if !system.is_empty() {
        body["system"] = V::Array(system)
    }
    copy_fields(v, &mut body, &["temperature", "top_p"]);
    if let Some(stop) = v.get("stop") {
        body["stop_sequences"] = if stop.is_array() {
            stop.clone()
        } else {
            json!([stop])
        }
    }
    if let Some(tools) = v["tools"].as_array() {
        body["tools"] = V::Array(
            tools
                .iter()
                .map(|t| {
                    let f = &t["function"];
                    let mut tool = json!({"name":f["name"],"input_schema":f["parameters"]});
                    copy_fields(f, &mut tool, &["description", "strict"]);
                    tool
                })
                .collect(),
        );
        let c = &v["tool_choice"];
        body["tool_choice"] = if c.is_object() {
            json!({"type":"tool","name":c["function"]["name"]})
        } else if c == "required" {
            json!({"type":"any"})
        } else {
            json!({"type":c.as_str().unwrap_or("auto")})
        };
        if let Some(enabled) = v["parallel_tool_calls"].as_bool() {
            body["tool_choice"]["disable_parallel_tool_use"] = json!(!enabled)
        }
    }
    Ok(body)
}

pub fn chat(v: &V, stream: bool, usage: &V, next: &mut usize) -> Result<V> {
    let mut message = json!({"role":"assistant"});
    let mut calls = vec![];
    let mut text = String::new();
    if stream {
        let b = &v["content_block"];
        let d = &v["delta"];
        if b["type"] == "tool_use" {
            let mut call = function(&b["id"], &b["name"], &json!(""));
            call["index"] = json!(*next);
            *next += 1;
            calls.push(call);
        } else if d["type"] == "input_json_delta" {
            calls.push(json!({"index":next.checked_sub(1).context("tool start")?,"function":{"arguments":d["partial_json"]}}));
        } else {
            text.push_str(field(b, "text"));
            text.push_str(field(d, "text"));
            if d["thinking"].is_string() {
                message["reasoning_content"] = d["thinking"].clone()
            }
        }
    } else {
        for b in v["content"].as_array().context("blocks")? {
            match field(b, "type") {
                "tool_use" => calls.push(function(
                    &b["id"],
                    &b["name"],
                    &json!(b["input"].to_string()),
                )),
                "thinking" => message["reasoning_content"] = b["thinking"].clone(),
                _ => text.push_str(field(b, "text")),
            }
        }
    }
    if !calls.is_empty() {
        message["tool_calls"] = V::Array(calls)
    }
    if !text.is_empty() || message["tool_calls"].is_null() {
        message["content"] = json!(text)
    }
    let reason = if stream && v["type"] != "message_delta" {
        V::Null
    } else {
        match field(if stream { &v["delta"] } else { v }, "stop_reason") {
            "tool_use" => json!("tool_calls"),
            "max_tokens" => json!("length"),
            _ => json!("stop"),
        }
    };
    let key = if stream { "delta" } else { "message" };
    Ok(
        json!({"id":v["id"],"model":v["model"],"object":if stream{"chat.completion.chunk"}else{"chat.completion"},"choices":[{"index":0,key:message,"finish_reason":reason}],"usage":{"prompt_tokens":usage["input_tokens"],"completion_tokens":usage["output_tokens"]}}),
    )
}
