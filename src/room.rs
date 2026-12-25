use crate::{
    codec::{brief, clip},
    host,
    judge::{Judge, Phase::*},
    transport::{Channel, Pool, Stats},
    vault::{self, Vault},
};
use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use serde_json::{Value as V, json};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
pub const ROLES: [&str; 4] = ["Judge", "Planner", "Executor", "Specialist"];
#[derive(Default)]
pub struct Room {
    pub isolated: bool,
    pub resolving: bool,
    pub patch: Option<String>,
    pub events: VecDeque<V>,
    title: String,
    pub pending: V,
    pub state: String,
    reply: Option<tokio::sync::oneshot::Sender<String>>,
    control: Option<mpsc::Sender<V>>,
    seq: u64,
    started: u64,
    updated: u64,
    hops: u32,
    max_hops: u32,
}
#[derive(Clone)]
pub struct Hub {
    pub data: PathBuf,
    pub db: Vault,
    pub stopping: tokio::sync::watch::Sender<bool>,
    pub changed: tokio::sync::broadcast::Sender<String>,
    pub http: reqwest::Client,
    pub pool: Pool,
    pub active: Arc<std::sync::atomic::AtomicUsize>,
    pub rooms: Arc<Mutex<HashMap<String, Room>>>,
    pub clients: Arc<Mutex<HashMap<String, Instant>>>,
}
pub fn field<'a>(v: &'a V, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
impl Hub {
    pub fn new(db: Vault) -> Result<Self> {
        Ok(Self {
            data: std::env::current_dir()?.join(".libraport"),
            db,
            http: crate::transport::client()?,
            stopping: tokio::sync::watch::channel(false).0,
            changed: tokio::sync::broadcast::channel(256).0,
            pool: Pool::default(),
            active: Default::default(),
            rooms: Default::default(),
            clients: Default::default(),
        })
    }
    pub fn rooms(&self) -> Result<std::sync::MutexGuard<'_, HashMap<String, Room>>> {
        self.rooms
            .lock()
            .map_err(|_| anyhow::anyhow!("room unavailable"))
    }
    pub async fn record(&self, id: &str, role: &str, kind: &str, text: &str) -> Result<()> {
        let hub = self.clone();
        let (id, role, kind, text) = (
            id.to_owned(),
            role.to_owned(),
            kind.to_owned(),
            text.to_owned(),
        );
        tokio::task::spawn_blocking(move || hub.emit(&id, &role, &kind, &text)).await?
    }
    pub fn emit(&self, id: &str, role: &str, kind: &str, text: &str) -> Result<()> {
        let mut rooms = self.rooms()?;
        let room = rooms.get_mut(id).context("thread missing")?;
        let state = if kind == "phase" { text } else { &room.state };
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis();
        let hops = room.hops
            + u32::from(
                kind == "phase"
                    && text == "Consulting"
                    && room.state != "Consulting"
                    && room.state != "Paused",
            );
        let meta = json!({"role":role,"kind":kind,"seq":room.seq+1,"state":state,"at":at,"hops":hops,"max_hops":room.max_hops});
        self.db.tx(|db| {
            db.execute(
                "INSERT INTO events(thread,at,meta) VALUES(?,unixepoch(),?)",
                rusqlite::params![id, meta.to_string()],
            )?;
            Ok(())
        })?;
        room.apply(&meta);
        let _ = self.changed.send(id.to_owned());
        let mut event = meta;
        event["text"] = json!(if kind == "diff" {
            text
        } else {
            clip(text, 16384)
        });
        if kind == "delta" {
            if let Some(last) = room.events.back_mut().filter(|e| {
                e["kind"] == "delta"
                    && e["role"] == role
                    && field(e, "text").len() + text.len() < 16384
            }) {
                event["text"] = json!(format!("{}{text}", field(last, "text")));
                *last = event;
                return Ok(());
            }
        }
        room.events.push_back(event);
        if room.events.len() > 256 {
            room.events.pop_front();
        }
        Ok(())
    }
    pub fn list(&self) -> Result<V> {
        let costs=self.db.rows("SELECT json_object('owner',keyid,'cost',sum(details->>'cost')) FROM billing GROUP BY keyid")?;
        Ok(V::Array(
            self.rooms()?
                .iter()
                .map(|(id, r)| json!({"thread":id,"title":r.title,"isolated":r.isolated,"state":r.state,"started":r.started,"updated":r.updated,"cost":costs.iter().find(|v|v["owner"]==*id).map(|v|&v["cost"]),"hops":r.hops,"max_hops":r.max_hops,"seq":r.seq,"pending":r.pending}))
                .collect(),
        ))
    }
    pub fn dispatch(&self, args: &V) -> Result<V> {
        let goal = field(args, "text");
        ensure!(
            !goal.trim().is_empty() && goal.len() <= 32768,
            "invalid goal"
        );
        self.db.chain("Judge")?;
        let dir = std::fs::canonicalize(
            args["workspace"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("."),
        )?;
        ensure!(dir.is_dir(), "workspace");
        let id = vault::id()?;
        let (tx, rx) = mpsc::channel(32);
        let writer = if args["writer"] == "Specialist" {
            "Specialist"
        } else {
            "Executor"
        };
        let judge = Judge::new(
            writer,
            args["max_hops"].as_u64().unwrap_or(3).min(20) as u32,
        );
        let timeout = args["seconds"].as_u64().unwrap_or(900).clamp(1, 7200);
        let budget = args["budget"].as_f64().unwrap_or(2.0);
        ensure!(budget > 0., "budget");
        let isolated = args["isolate"] == true;
        if isolated {
            ensure!(
                dir.ancestors().any(|p| p.join(".git").exists()),
                "Git repository required"
            );
        }
        let job = Job {
            hub: self.clone(),
            id: id.clone(),
            dir,
            goal: goal.into(),
            judge,
            rx,
            remaining: budget,
            sessions: HashMap::new(),
            context: String::new(),
            history: HashMap::new(),
        };
        self.rooms()?.insert(
            id.clone(),
            Room {
                isolated,
                title: clip(goal, 96).to_owned(),
                state: "Triaging".into(),
                max_hops: job.judge.max_hops,
                control: Some(tx),
                ..Room::default()
            },
        );
        self.emit(&id, "User", "task", goal)?;
        tokio::spawn(async move {
            job.run(timeout, isolated).await;
        });
        Ok(json!({"thread":id}))
    }
    pub fn post(&self, id: &str, args: &V) -> Result<V> {
        let text = field(args, "text");
        ensure!(text.len() <= 32768, "message too large");
        let action = field(args, "action");
        ensure!(
            matches!(
                action,
                "" | "post"
                    | "pause"
                    | "resume"
                    | "stop"
                    | "transfer"
                    | "consult"
                    | "claim"
                    | "reply"
            ),
            "unknown action"
        );
        let mut rooms = self.rooms()?;
        let room = rooms.get_mut(id).context("thread")?;
        if action == "claim" || action == "reply" {
            ensure!(
                room.pending.is_object()
                    && room.pending["ticket"] == args["ticket"]
                    && room.pending["client"] == args["client"],
                "invalid ticket"
            );
            if action == "claim" {
                ensure!(room.pending["claimed"] != true, "claimed");
                self.db.ticket(id, "claimed", &room.pending)?;
                room.pending["claimed"] = json!(true);
                return Ok(room.pending.clone());
            }
            ensure!(room.pending["claimed"] == true, "claim first");
            self.db.ticket(id, "answered", &room.pending)?;
            room.reply
                .take()
                .context("expired")?
                .send(text.into())
                .map_err(|_| anyhow::anyhow!("expired"))?;
            return Ok(json!({"ok":true}));
        }
        if let Some(tx) = &room.control {
            tx.try_send(args.clone())
                .map_err(|_| anyhow::anyhow!("busy"))?;
        } else {
            ensure!(action.is_empty() || action == "post", "closed");
        }
        drop(rooms);
        self.emit(
            id,
            "User",
            if action.is_empty() { "post" } else { action },
            text,
        )?;
        Ok(json!({"ok":true}))
    }
}
struct Job {
    hub: Hub,
    id: String,
    dir: PathBuf,
    goal: String,
    judge: Judge,
    rx: mpsc::Receiver<V>,
    remaining: f64,
    sessions: HashMap<String, String>,
    context: String,
    history: HashMap<String, String>,
}
impl Job {
    async fn run(mut self, seconds: u64, isolated: bool) {
        let result = tokio::time::timeout(Duration::from_secs(seconds), async {
            if isolated {
                self.dir = crate::worktree::create(&self.hub, &self.id, &self.dir).await?;
            }
            self.relay().await
        })
        .await;
        if isolated {
            let stopped = matches!(&result,Ok(Err(e)) if e.downcast_ref::<Stop>().is_some_and(|s|s.0=="Stopped"));
            if stopped || !self.dir.starts_with(self.hub.data.join("worktrees")) {
                if crate::worktree::remove(&self.hub, &self.id).await.is_err() {
                    let _ = self
                        .hub
                        .record(&self.id, "Git", "diagnosis", "工作树创建或清理失败")
                        .await;
                }
            } else if crate::worktree::snapshot(&self.hub, &self.id)
                .await
                .is_err()
            {
                let _ = self
                    .hub
                    .record(
                        &self.id,
                        "Git",
                        "diagnosis",
                        "差异超限或无法读取，请检查工作树",
                    )
                    .await;
            }
        }
        let _ = self.hub.db.relinquish(&self.id).await;
        let state = if matches!(result, Ok(Ok(()))) && self.judge.phase == Done {
            "Done"
        } else {
            "NeedsHuman"
        };
        if state == "NeedsHuman" {
            let reason = match result {
                Err(_) => "Timeout",
                Ok(Err(ref e)) => e
                    .downcast_ref::<Stop>()
                    .map(|s| s.0)
                    .unwrap_or("Check channel and workspace"),
                _ => "Hop limit",
            };
            let _ = self
                .hub
                .record(
                    &self.id,
                    "Judge",
                    "diagnosis",
                    &json!({"reason":reason,"seats":self.history,"hops":self.judge.hops})
                        .to_string(),
                )
                .await;
        }
        if let Ok(mut rooms) = self.hub.rooms() {
            if let Some(r) = rooms.get_mut(&self.id) {
                r.control = None;
                r.pending = V::Null;
                r.reply = None;
            }
        }
        let _ = self.hub.record(&self.id, "Judge", "phase", state).await;
    }
    async fn relay(&mut self) -> Result<()> {
        let mut paused = false;
        let mut execution_brief = false;
        while !matches!(self.judge.phase, Done | NeedsHuman) {
            ensure!(self.remaining > 0., Stop("Budget"));
            let phase = self.judge.phase;
            let seat = if execution_brief {
                "Judge"
            } else {
                self.judge.seat()
            }
            .to_owned();
            let write = phase == Executing && !execution_brief;
            if write && !paused {
                self.hub
                    .db
                    .acquire(&self.dir.to_string_lossy(), &self.id, &seat)
                    .await
                    .map_err(|_| Stop("Workspace busy"))?;
            } else {
                self.hub.db.relinquish(&self.id).await?;
            }
            let instruction = if execution_brief {
                "Return a compact ExecutionBrief as JSON with goal, steps and acceptance checks."
            } else {
                match phase {
                    Triaging => {
                        "For a simple question return JSON {\"answer\":\"...\"}. For engineering return {\"plan\":true}."
                    }
                    Planning => {
                        "Read only. Provide plan and acceptance criteria. Return JSON consult_specialist with a question if stuck."
                    }
                    Executing => {
                        "Implement and verify the brief. Report concrete evidence. Return JSON with error on failure or consult_specialist to request help."
                    }
                    Consulting => "Read only. Diagnose and propose a minimal patch.",
                    _ => {
                        "Review evidence against acceptance checks. Return JSON {\"passed\":true,\"summary\":\"...\"} or {\"error\":\"...\"}."
                    }
                }
            };
            let prompt = format!("{instruction}\nGoal: {}\n{}", self.goal, self.context);
            self.hub
                .record(
                    &self.id,
                    &seat,
                    if execution_brief && !paused {
                        "activity"
                    } else {
                        "phase"
                    },
                    if paused {
                        "Paused"
                    } else if execution_brief {
                        "ExecutionBrief"
                    } else {
                        match phase {
                            Triaging => "Triaging",
                            Executing => "Executing",
                            Planning => "Planning",
                            Consulting => "Consulting",
                            _ => "Reviewing",
                        }
                    },
                )
                .await?;
            let result = tokio::select! {
                biased;
                message = self.rx.recv() => {
                    let message = message.context("closed")?;
                    self.clear()?;
                    match field(&message, "action") {
                        "pause" => paused = true,
                        "resume" => paused = false,
                        "stop" => bail!(Stop("Stopped")),
                        "transfer" => {
                            let writer = field(&message, "writer");
                            ensure!(matches!(writer, "Executor" | "Specialist"), "writer");
                            self.judge.writer = writer.into();
                            self.judge.phase = Executing;
                            execution_brief = false;
                            paused = false;
                        }
                        action if action=="consult"||field(&message,"text").split_whitespace().next().is_some_and(|s|s.eq_ignore_ascii_case("@specialist")) => {
                            self.hub.db.relinquish(&self.id).await?;
                            self.judge.advance(false, true, None);
                            execution_brief = false;
                            let diff = host::diff(&self.dir).await.unwrap_or_default();
                            self.context = brief(&self.goal, &self.context, &diff, field(&message, "text")).to_string();
                            self.hub.record(&self.id,"Judge","brief",&self.context).await?;
                            paused = false;
                        }
                        _ => {
                            let target=field(&message,"text").split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
                            match target.as_str(){
                                "@judge"=>{self.judge.phase=Triaging;execution_brief=false;}
                                "@planner"=>{self.judge.phase=Planning;execution_brief=false;}
                                "@executor"=>{self.judge.writer="Executor".into();self.judge.phase=Executing;execution_brief=false;}
                                _=>{}
                            }
                            self.goal.push(char::from(10));
                            self.goal.push_str(field(&message, "text"));
                            ensure!(self.goal.len() <= 65536, "goal limit");
                        }
                    }
                    continue;
                }
                result = checked_call(phase,execution_brief,&self.hub, &self.id, &seat, &self.dir, &prompt, write,
                              &mut self.sessions, &mut self.remaining), if !paused => result
            };
            self.clear()?;
            let answer = match result {
                Ok(a) => a,
                Err(e) if write && e.downcast_ref::<Stop>().is_none() => {
                    json!({"error":"execution failed"}).to_string()
                }
                Err(e) => return Err(e),
            };
            self.hub
                .record(
                    &self.id,
                    &seat,
                    if execution_brief { "brief" } else { "answer" },
                    &answer,
                )
                .await?;
            self.history
                .insert(seat.clone(), clip(&answer, 1500).into());
            let obj = object(&answer).unwrap_or(V::Null);
            if execution_brief {
                execution_brief = false;
                self.context = clip(&answer, 6000).into();
                continue;
            }
            let failure = obj["error"].as_str().or_else(|| {
                (phase == Reviewing && obj["passed"] != true).then_some("Acceptance incomplete")
            });
            let ask = obj.get("consult_specialist").is_some();
            if phase == Reviewing && failure.is_some() {
                self.judge.phase = Executing;
            }
            self.judge.advance(
                obj["answer"].is_string(),
                ask || phase == Reviewing && failure.is_some(),
                failure,
            );
            if self.judge.phase == Consulting {
                self.hub.db.relinquish(&self.id).await?;
                let diff = host::diff(&self.dir).await.unwrap_or_default();
                self.context = brief(
                    &self.goal,
                    &self.context,
                    &diff,
                    failure.unwrap_or_else(|| field(&obj, "consult_specialist")),
                )
                .to_string();
                self.hub
                    .record(&self.id, "Judge", "brief", &self.context)
                    .await?;
            } else {
                self.context = clip(&answer, 6000).into();
                execution_brief = phase == Planning && self.judge.phase == Executing;
            }
        }
        Ok(())
    }
    fn clear(&self) -> Result<()> {
        if let Some(r) = self.hub.rooms()?.get_mut(&self.id) {
            r.pending = V::Null;
            r.reply = None;
        }
        Ok(())
    }
}
#[derive(Debug)]
struct Stop(&'static str);
impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Stop {}
fn object(text: &str) -> Option<V> {
    text.match_indices('{').take(32).find_map(|(offset, _)| {
        serde_json::Deserializer::from_str(&text[offset..])
            .into_iter::<V>()
            .next()?
            .ok()
            .filter(V::is_object)
    })
}
async fn checked_call(
    phase: crate::judge::Phase,
    brief: bool,
    hub: &Hub,
    id: &str,
    seat: &str,
    dir: &std::path::Path,
    prompt: &str,
    write: bool,
    sessions: &mut HashMap<String, String>,
    remaining: &mut f64,
) -> Result<String> {
    if seat != "Judge" {
        return call(hub, id, seat, dir, prompt, write, sessions, remaining).await;
    }
    let mut instruction = format!(
        "{prompt}
Return one JSON object without prose or fences."
    );
    for attempt in 0..2 {
        let answer = call(hub, id, seat, dir, &instruction, write, sessions, remaining).await?;
        if let Some(v) = object(&answer) {
            let valid = if brief {
                v["steps"].is_array() && !v["acceptance"].is_null()
            } else if phase == Reviewing {
                v["passed"].is_boolean() || v["error"].is_string()
            } else {
                v["answer"].is_string() || v["plan"] == true || v["consult_specialist"].is_string()
            };
            if valid {
                return Ok(v.to_string());
            }
        }
        if attempt == 0 {
            hub.record(id, seat, "activity", "裁判输出格式无效，正在修复")
                .await?;
            instruction = format!(
                "{prompt}
Repair only the JSON format and required fields of this response. Return one object.
{}",
                clip(&answer, 4096)
            );
        }
    }
    bail!(Stop("Invalid Judge JSON after repair"))
}
async fn call(
    hub: &Hub,
    id: &str,
    seat: &str,
    dir: &std::path::Path,
    prompt: &str,
    write: bool,
    sessions: &mut HashMap<String, String>,
    remaining: &mut f64,
) -> Result<String> {
    let role = seat.to_owned();
    let channels = hub
        .db
        .run(move |db| db.chain(&role))
        .await
        .map_err(|_| Stop("Configure role"))?;
    for (hops, channel) in channels.into_iter().enumerate() {
        hub.record(id, seat, "channel", &channel.name).await?;
        let mut started = false;
        let result = match channel.kind.as_str() {
            "cli" => {
                let key = format!("{seat}:{}:{write}", channel.name);
                let session = sessions.get(&key).cloned().unwrap_or_default();
                let mut failure = String::new();
                let result =
                    host::execute(&json!(channel), dir, prompt, write, &session, |event| {
                        started = true;
                        if let Some(s) = event["session"].as_str() {
                            sessions.insert(key.clone(), s.into());
                        }
                        if event["failed"] == true {
                            failure = clip(field(&event, "text"), 1000).into();
                        }
                        // The CLI parser requires an ordered synchronous callback.
                        tokio::task::block_in_place(|| {
                            hub.emit(id, seat, "delta", field(&event, "text"))
                        })
                    })
                    .await;
                if result
                    .as_ref()
                    .is_err_and(|e| e.to_string() == "repeated failure")
                {
                    return Ok(json!({"consult_specialist":format!("Repeated command failures: {failure}")}).to_string());
                }
                if result
                    .as_ref()
                    .is_err_and(|e| e.to_string() == "read-only violation")
                {
                    bail!(Stop("Read-only violation"))
                }
                result
            }
            "mcp" => {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let pending = json!({"ticket":vault::id()?,"client":channel.model,"role":seat,"write":write,"workspace":dir,"prompt":prompt});
                let thread = id.to_owned();
                let pending = hub
                    .db
                    .run(move |db| {
                        db.ticket(&thread, "offered", &pending)?;
                        Ok(pending)
                    })
                    .await?;
                {
                    let mut rooms = hub.rooms()?;
                    let r = rooms.get_mut(id).context("thread")?;
                    r.pending = pending;
                    r.reply = Some(tx);
                }
                let result = tokio::time::timeout(Duration::from_secs(90), rx).await;
                {
                    let mut rooms = hub.rooms()?;
                    let r = rooms.get_mut(id).context("thread")?;
                    started = r.pending["claimed"] == true;
                    r.pending = V::Null;
                    r.reply = None;
                }
                match result {
                    Ok(Ok(a)) => Ok(a),
                    _ => Err(anyhow::anyhow!("session timeout")),
                }
            }
            _ => {
                api(
                    hub,
                    id,
                    seat,
                    channel,
                    prompt,
                    remaining,
                    hops,
                    &mut started,
                )
                .await
            }
        };
        if result.is_ok() || started || result.as_ref().is_err_and(|e| e.is::<Stop>()) {
            return result;
        }
    }
    bail!(Stop("Channel unavailable"))
}
async fn api(
    hub: &Hub,
    id: &str,
    seat: &str,
    channel: Channel,
    prompt: &str,
    remaining: &mut f64,
    hops: usize,
    started: &mut bool,
) -> Result<String> {
    let begin = Instant::now();
    let stats = Stats::default();
    let rates = channel.rates();
    let input_cost = rates.ceiling((prompt.len() + 64) as u64, 0);
    ensure!(input_cost <= *remaining, Stop("Budget"));
    let output_rate = rates.output.max(rates.reasoning);
    let limit = if output_rate > 0. {
        (((*remaining - input_cost) * 1_000_000. / output_rate) as usize).min(4096)
    } else {
        4096
    };
    ensure!(limit > 0, Stop("Budget"));
    let body = json!({"messages":[{"role":"user","content":prompt}],"stream":true,"stream_options":{"include_usage":true},"max_tokens":limit});
    let mut answer = String::new();
    let result: Result<()> = async {
        let mut pump = hub
            .pool
            .start(
                &hub.http,
                vec![channel],
                body,
                crate::transport::Protocol::Chat,
                stats.clone(),
            )
            .await
            .map_err(|_| anyhow::anyhow!("upstream"))?;
        while let Some(frame) = pump.next().await {
            let frame = frame?;
            *started = true;
            for line in frame.lines() {
                let Some(data) = line.strip_prefix("data: ") else {
                    continue;
                };
                if data.trim() == "[DONE]" {
                    break;
                }
                let value: V = serde_json::from_str(data)?;
                if let Some(text) = value["choices"][0]["delta"]["content"].as_str() {
                    answer.push_str(text);
                    hub.record(id, seat, "delta", text).await?;
                }
            }
        }
        Ok(())
    }
    .await;
    let details = {
        let m = stats.lock().map_err(|_| anyhow::anyhow!("metrics"))?;
        let usage = if !*started {
            json!({})
        } else if m.usage.is_null() {
            json!({"estimated":true,"input_tokens":prompt.len().div_ceil(4),"output_tokens":answer.len().div_ceil(4)})
        } else {
            m.usage.clone()
        };
        let billing = vault::breakdown(&usage, rates);
        *remaining -= billing["total"].as_f64().context("cost")?;
        let ms = begin.elapsed().as_millis();
        let tokens = usage["completion_tokens"]
            .as_u64()
            .or(usage["output_tokens"].as_u64())
            .unwrap_or_default();
        let tpot = ms.saturating_sub(m.ttft) / u128::from(tokens.saturating_sub(1).max(1));
        json!({"endpoint":"room","consumer":format!("room:{seat}"),"ms":ms,"tpot":tpot,"hops":hops,"channel":m.channel,"usage":usage,"ttft":m.ttft,"cost":billing["total"],"billing":billing,"attempts":m.attempts,"status":if result.is_err()&&m.status<=200{502}else{m.status}})
    };
    let owner = id.to_owned();
    hub.db
        .run(move |db| {
            db.tx(|tx| {
                tx.execute(
                    "INSERT INTO ledger VALUES(?,?,unixepoch(),?)",
                    rusqlite::params![vault::id()?, owner, details.to_string()],
                )?;
                Ok(())
            })
        })
        .await?;
    ensure!(*remaining >= 0., Stop("Budget"));
    result?;
    ensure!(!answer.is_empty(), "empty response");
    Ok(answer)
}
impl Room {
    fn apply(&mut self, meta: &V) {
        self.seq = meta["seq"].as_u64().unwrap_or_default();
        self.state = field(meta, "state").into();
        self.updated = meta["at"].as_u64().unwrap_or_default();
        if self.started == 0 {
            self.started = self.updated;
        }
        self.hops = meta["hops"].as_u64().unwrap_or_default() as u32;
        self.max_hops = meta["max_hops"].as_u64().unwrap_or(3) as u32;
    }
}
impl Hub {
    pub fn recover(&self) -> Result<()> {
        let mut rooms = self.rooms()?;
        self.db.change(|db|{
            db.execute_batch("INSERT OR REPLACE INTO ledger SELECT id,keyid,started,details FROM billing WHERE id NOT IN (SELECT id FROM ledger); DELETE FROM leases; DELETE FROM samples WHERE expires<=unixepoch(); UPDATE ledger SET details=json_set(json_remove(details,'$.reserved'),'$.status',499) WHERE details='{}' OR json_type(details,'$.reserved') IS NOT NULL;")?;
            let mut stmt=db.prepare("SELECT thread,meta FROM events WHERE thread IS NOT NULL ORDER BY seq")?;
            let mut rows=stmt.query([])?;
            while let Some(row)=rows.next()? {
                let id:String=row.get(0)?;
                let mut meta:V=serde_json::from_str(&row.get::<_,String>(1)?)?;
                if meta["kind"]=="cleared" {rooms.remove(&id);continue;}
                if !meta["seq"].is_u64(){continue;}
                let room=rooms.entry(id).or_default();
                if meta["state"]=="ExecutionBrief" {meta["state"]=json!("Executing");meta["kind"]=json!("activity");}
                if meta["state"]==""{meta["state"]=json!("Triaging");}
                room.apply(&meta);
                if meta["kind"]=="delta" {continue;}
                meta["text"]=if meta["kind"]=="phase"{meta["state"].clone()}else{json!(match field(&meta,"kind"){"task"=>"已发起任务","channel"=>"已选择通道","brief"=>"已生成交接单","answer"=>"席位已回复","post"=>"用户已补充说明","activity"=>"正在整理执行交接单","diff"=>"已生成工作树差异","diagnosis"=>"已生成诊断","interrupted"=>"服务重启中断了接力","applied"=>"补丁已应用","discarded"=>"已丢弃隔离工作树","stop"=>"已停止任务","transfer"=>"已移交写锁","consult"=>"已请求会诊",_=>"已记录会话操作"})};
                room.events.push_back(meta);
                if room.events.len()>256 {room.events.pop_front();}
            }
            Ok(())
        })?;
        let interrupted = rooms
            .iter()
            .filter(|(_, r)| !matches!(r.state.as_str(), "Done" | "NeedsHuman"))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        drop(rooms);
        for id in interrupted {
            self.emit(&id, "Judge", "interrupted", "Interrupted by restart")?;
            self.emit(&id, "Judge", "phase", "NeedsHuman")?;
        }
        Ok(())
    }
}
