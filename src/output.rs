use crate::{codec::TOTAL, room::field, vault};
use anyhow::{Context, Result, ensure};
use serde_json::{Value as V, json};
use std::collections::HashMap;

struct Block {
    id: String,
    name: String,
    value: String,
    tool: bool,
}
impl Block {
    fn item(&self, anth: bool, done: bool) -> Result<V> {
        let status = if done { "completed" } else { "in_progress" };
        let value = if done { &self.value } else { "" };
        Ok(match (anth, self.tool) {
            (true, true) => {
                let input: V = if value.is_empty() {
                    json!({})
                } else {
                    serde_json::from_str(value)?
                };
                json!({"type":"tool_use","id":self.id,"name":self.name,"input":input})
            }
            (true, false) => json!({"type":"text","text":value}),
            (false, true) => {
                json!({"id":format!("fc_{}",self.id),"type":"function_call","status":status,"call_id":self.id,"name":self.name,"arguments":value})
            }
            (false, false) => {
                json!({"id":self.id,"type":"message","role":"assistant","status":status,"content":if done{json!([part(value)])}else{json!([])}})
            }
        })
    }
}
fn part(s: &str) -> V {
    json!({"type":"output_text","text":s,"annotations":[]})
}
pub struct Output {
    anth: bool,
    model: String,
    id: String,
    created: u64,
    sequence: u64,
    bytes: usize,
    blocks: Vec<Block>,
    indices: HashMap<Option<u64>, usize>,
    input: u64,
    output: u64,
    limited: bool,
    done: bool,
}
impl Output {
    pub fn new(anth: bool, model: String) -> Result<Self> {
        let prefix = if anth { "msg" } else { "resp" };
        Ok(Self {
            anth,
            model,
            id: format!("{prefix}_{}", vault::id()?),
            created: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_secs(),
            sequence: 0,
            bytes: 0,
            blocks: vec![],
            indices: HashMap::new(),
            input: 0,
            output: 0,
            limited: false,
            done: false,
        })
    }
    fn envelope(&self, done: bool) -> Result<V> {
        let mut items = vec![];
        if done {
            for block in &self.blocks {
                items.push(block.item(self.anth, true)?);
            }
        }
        let mut usage = json!({"input_tokens":self.input,"output_tokens":self.output});
        if self.anth {
            let reason = if self.limited {
                "max_tokens"
            } else if self.blocks.iter().any(|b| b.tool) {
                "tool_use"
            } else {
                "end_turn"
            };
            Ok(
                json!({"id":self.id,"type":"message","model":self.model,"role":"assistant","content":items,"stop_reason":done.then_some(reason),"stop_sequence":null,"usage":usage}),
            )
        } else {
            usage["total_tokens"] = json!(self.input.saturating_add(self.output));
            Ok(
                json!({"id":self.id,"object":"response","model":self.model,"created_at":self.created,"status":if !done{"in_progress"}else if self.limited{"incomplete"}else{"completed"},"incomplete_details":if self.limited{json!({"reason":"max_output_tokens"})}else{V::Null},"output":items,"usage":usage,"error":null,"parallel_tool_calls":true,"tools":[],"tool_choice":"auto"}),
            )
        }
    }
    fn event(&mut self, out: &mut String, kind: &str, mut v: V) {
        v["type"] = json!(kind);
        if !self.anth {
            v["sequence_number"] = json!(self.sequence)
        }
        self.sequence += 1;
        out.push_str(&format!("event: {kind}\ndata: {v}\n\n"));
    }
    fn append(
        &mut self,
        out: &mut String,
        index: Option<u64>,
        call: &V,
        delta: &str,
        stream: bool,
    ) -> Result<()> {
        let tool = index.is_some();
        let i = if let Some(&i) = self.indices.get(&index) {
            i
        } else {
            let i = self.blocks.len();
            ensure!(i < 256, "too many blocks");
            let id = if tool {
                call["id"].as_str().context("call id")?.to_owned()
            } else {
                format!("msg_{}_{}", self.id, i)
            };
            let name = field(&call["function"], "name");
            ensure!(id.len() <= 512 && name.len() <= 512, "tool metadata");
            let block = Block {
                id: id.clone(),
                name: name.into(),
                value: String::new(),
                tool,
            };
            if stream {
                let item = block.item(self.anth, false)?;
                if self.anth {
                    self.event(
                        out,
                        "content_block_start",
                        json!({"index":i,"content_block":item}),
                    )
                } else {
                    self.event(
                        out,
                        "response.output_item.added",
                        json!({"output_index":i,"item":item}),
                    );
                    if !tool {
                        self.event(out,"response.content_part.added",json!({"item_id":id,"output_index":i,"content_index":0,"part":part("")}))
                    }
                }
            }
            self.blocks.push(block);
            self.indices.insert(index, i);
            i
        };
        self.blocks[i].value.push_str(delta);
        if stream && !delta.is_empty() {
            if self.anth {
                let d = if tool {
                    json!({"type":"input_json_delta","partial_json":delta})
                } else {
                    json!({"type":"text_delta","text":delta})
                };
                self.event(out, "content_block_delta", json!({"index":i,"delta":d}));
            } else {
                let id = &self.blocks[i].id;
                if tool {
                    self.event(
                        out,
                        "response.function_call_arguments.delta",
                        json!({"output_index":i,"item_id":format!("fc_{id}"),"delta":delta}),
                    )
                } else {
                    self.event(
                        out,
                        "response.output_text.delta",
                        json!({"output_index":i,"item_id":id,"content_index":0,"delta":delta}),
                    )
                }
            }
        }
        Ok(())
    }
    fn finish(&mut self, out: &mut String) -> Result<()> {
        let result = self.envelope(true)?;
        for i in 0..self.blocks.len() {
            if self.anth {
                self.event(out, "content_block_stop", json!({"index":i}));
                continue;
            }
            let item = &result["output"][i];
            let id = &item["id"];
            if self.blocks[i].tool {
                self.event(out,"response.function_call_arguments.done",json!({"output_index":i,"item_id":id,"arguments":item["arguments"],"name":item["name"]}))
            } else {
                let part = &item["content"][0];
                self.event(
                    out,
                    "response.output_text.done",
                    json!({"output_index":i,"item_id":id,"content_index":0,"text":part["text"]}),
                );
                self.event(
                    out,
                    "response.content_part.done",
                    json!({"output_index":i,"item_id":id,"content_index":0,"part":part}),
                );
            }
            self.event(
                out,
                "response.output_item.done",
                json!({"output_index":i,"item":item}),
            );
        }
        if self.anth {
            self.event(out,"message_delta",json!({"delta":{"stop_reason":result["stop_reason"],"stop_sequence":null},"usage":result["usage"]}));
            self.event(out, "message_stop", json!({}));
        } else {
            self.event(
                out,
                if self.limited {
                    "response.incomplete"
                } else {
                    "response.completed"
                },
                json!({"response":result}),
            )
        }
        self.done = true;
        Ok(())
    }
    pub fn convert(&mut self, data: String, stream: bool) -> Result<String> {
        let mut out = String::new();
        for line in data.lines() {
            let payload = if stream {
                let Some(line) = line.strip_prefix("data:") else {
                    continue;
                };
                line.trim()
            } else {
                line
            };
            ensure!(!self.done, "duplicate completion");
            if payload == "[DONE]" {
                self.finish(&mut out)?;
                continue;
            }
            let v: V = serde_json::from_str(payload)?;
            self.input = v["usage"]["prompt_tokens"].as_u64().unwrap_or(self.input);
            self.output = v["usage"]["completion_tokens"]
                .as_u64()
                .unwrap_or(self.output);
            if stream && self.sequence == 0 {
                let initial = self.envelope(false)?;
                if self.anth {
                    self.event(&mut out, "message_start", json!({"message":initial}))
                } else {
                    self.event(&mut out, "response.created", json!({"response":initial}));
                    self.event(
                        &mut out,
                        "response.in_progress",
                        json!({"response":initial}),
                    );
                }
            }
            let choice = &v["choices"][0];
            self.limited |= choice["finish_reason"] == "length";
            let msg = &choice[if stream { "delta" } else { "message" }];
            if let Some(text) = msg["content"].as_str().filter(|s| !s.is_empty()) {
                self.append(&mut out, None, &V::Null, text, stream)?
            }
            for (i, call) in msg["tool_calls"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let index = call["index"].as_u64().unwrap_or(i as u64);
                self.append(
                    &mut out,
                    Some(index),
                    call,
                    field(&call["function"], "arguments"),
                    stream,
                )?;
            }
            if !stream {
                out = self.envelope(true)?.to_string()
            }
            ensure!(out.len() <= TOTAL, "output limit");
        }
        self.bytes += out.len();
        ensure!(self.bytes <= TOTAL, "output limit");
        Ok(out)
    }
}
