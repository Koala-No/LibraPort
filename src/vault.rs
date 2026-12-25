use crate::transport::{Channel, Rates, Stats};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, OsRng, Payload, rand_core::RngCore},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0; N];
    OsRng
        .try_fill_bytes(&mut b)
        .map_err(|_| anyhow::anyhow!("randomness unavailable"))?;
    Ok(b)
}
pub fn id() -> Result<String> {
    Ok(hex::encode(random::<16>()?))
}
pub fn digest(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}
fn hash(s: &str) -> String {
    hex::encode(Sha256::digest(s))
}
// Windows protects each envelope key under the signed-in account.
#[cfg(windows)]
fn dpapi(data: &[u8], seal: bool) -> Result<Vec<u8>> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len().try_into()?,
            pbData: data.as_ptr().cast_mut(),
        };
        let mut out = CRYPT_INTEGER_BLOB::default();
        let null = std::ptr::null_mut();
        let ok = if seal {
            CryptProtectData(
                &input,
                null,
                null.cast(),
                null.cast(),
                null.cast(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null.cast(),
                null.cast(),
                null.cast(),
                null.cast(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        ensure!(
            ok != 0 && !out.pbData.is_null(),
            "Windows vault unavailable"
        );
        let result = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}
fn master(path: &Path) -> Result<[u8; 32]> {
    if let Ok(key) = std::env::var("LIBRAPORT_MASTER_KEY") {
        ensure!(key.len() >= 32, "master key too short");
        return Ok(Sha256::digest(key).into());
    }
    if path == Path::new(":memory:") {
        return random();
    }
    let keyfile = path.with_extension("key");
    if !keyfile.exists() {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let key = random::<32>()?;
        #[cfg(windows)]
        let key = dpapi(&key, true)?;
        let mut file = options.open(&keyfile)?;
        file.write_all(&key)?;
        file.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            keyfile.metadata()?.permissions().mode() & 0o077 == 0,
            "keyfile permissions"
        );
    }
    let bytes = std::fs::read(keyfile)?;
    #[cfg(windows)]
    let bytes = dpapi(&bytes, false)?;
    bytes.try_into().map_err(|_| anyhow::anyhow!("bad keyfile"))
}
fn cipher(key: &[u8]) -> Result<Aes256Gcm> {
    Aes256Gcm::new_from_slice(key).map_err(|_| anyhow::anyhow!("invalid envelope"))
}
#[derive(Clone)]
pub struct Vault(Arc<Mutex<Connection>>, [u8; 32]);
impl Vault {
    pub fn inspect(path: &Path) -> Result<Self> {
        ensure!(
            path.with_extension("key").exists() || std::env::var("LIBRAPORT_MASTER_KEY").is_ok(),
            "missing key"
        );
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_secs(5))?;
        Ok(Self(Arc::new(Mutex::new(db)), master(path)?))
    }

    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        ensure!(version <= 3, "unsupported database version");
        db.execute_batch("PRAGMA journal_mode=WAL;PRAGMA foreign_keys=ON;
 CREATE TABLE IF NOT EXISTS channels(name TEXT PRIMARY KEY,config TEXT,wrapped BLOB,nonce BLOB,secret BLOB);
 CREATE TABLE IF NOT EXISTS bindings(role TEXT PRIMARY KEY,chain TEXT);
 CREATE TABLE IF NOT EXISTS keys(id TEXT PRIMARY KEY,digest TEXT UNIQUE,remaining INTEGER,expires INTEGER DEFAULT 0);
 CREATE TABLE IF NOT EXISTS samples(keyid TEXT REFERENCES keys(id) ON DELETE CASCADE,expires INTEGER,prompt TEXT);
 CREATE TABLE IF NOT EXISTS ledger(id TEXT PRIMARY KEY,keyid TEXT,started INTEGER,details TEXT);
 CREATE TABLE IF NOT EXISTS leases(path TEXT PRIMARY KEY,thread TEXT UNIQUE,writer TEXT);
 CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY,thread TEXT,at INTEGER,meta TEXT);")?;
        db.execute_batch(include_str!("events.sql"))?;
        if version < 3 {
            db.execute_batch("BEGIN IMMEDIATE; CREATE INDEX IF NOT EXISTS ledger_time ON ledger(started); PRAGMA user_version=3; COMMIT;")?;
        }
        Ok(Self(Arc::new(Mutex::new(db)), master(path)?))
    }
    pub async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Self) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let vault = self.clone();
        tokio::task::spawn_blocking(move || f(&vault)).await?
    }
    pub fn tx<T>(&self, f: impl FnOnce(&rusqlite::Transaction) -> Result<T>) -> Result<T> {
        let mut db = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("database unavailable"))?;
        let mode = if db.is_readonly("main")? {
            rusqlite::TransactionBehavior::Deferred
        } else {
            rusqlite::TransactionBehavior::Immediate
        };
        let tx = db.transaction_with_behavior(mode)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }
    pub fn rows(&self, sql: &str) -> Result<Vec<V>> {
        self.tx(|db| {
            let mut stmt = db.prepare(sql)?;
            let mut out = vec![];
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                out.push(serde_json::from_str(&row?)?);
            }
            Ok(out)
        })
    }
    pub fn save(&self, c: &Channel) -> Result<()> {
        let dek = random::<32>()?;
        let nonce = random::<12>()?;
        let config = serde_json::to_string(c)?;
        let secret = cipher(&dek)?
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: c.key.as_bytes(),
                    aad: config.as_bytes(),
                },
            )
            .map_err(|_| anyhow::anyhow!("seal failed"))?;
        let wrapped = cipher(&self.1)?
            .encrypt(Nonce::from_slice(&nonce), dek.as_slice())
            .map_err(|_| anyhow::anyhow!("wrap failed"))?;
        self.tx(|db| {
            db.execute(
                "INSERT OR REPLACE INTO channels VALUES(?,?,?,?,?)",
                params![c.name, config, wrapped, nonce.as_slice(), secret],
            )?;
            Ok(())
        })
    }
    pub fn channels(&self) -> Result<Vec<Channel>> {
        self.tx(|db| {
            let mut stmt =
                db.prepare("SELECT name,config,wrapped,nonce,secret FROM channels ORDER BY rowid")?;
            let mut rows = stmt.query([])?;
            let mut out = vec![];
            while let Some(row) = rows.next()? {
                let config: String = row.get(1)?;
                let mut c: Channel = serde_json::from_str(&config)?;
                let nonce: Vec<u8> = row.get(3)?;
                ensure!(
                    nonce.len() == 12 && row.get::<_, String>(0)? == c.name,
                    "invalid envelope"
                );
                let key = cipher(&self.1)?
                    .decrypt(
                        Nonce::from_slice(&nonce),
                        row.get::<_, Vec<u8>>(2)?.as_slice(),
                    )
                    .map_err(|_| anyhow::anyhow!("unwrap failed"))?;
                c.key = String::from_utf8(
                    cipher(&key)?
                        .decrypt(
                            Nonce::from_slice(&nonce),
                            Payload {
                                msg: &row.get::<_, Vec<u8>>(4)?,
                                aad: config.as_bytes(),
                            },
                        )
                        .map_err(|_| anyhow::anyhow!("open failed"))?,
                )?;
                out.push(c);
            }
            Ok(out)
        })
    }
    pub fn chain(&self, role: &str) -> Result<Vec<Channel>> {
        let names: Vec<String> = self.tx(|db| {
            let chain: String =
                db.query_row("SELECT chain FROM bindings WHERE role=?", [role], |r| {
                    r.get(0)
                })?;
            Ok(serde_json::from_str(&chain)?)
        })?;
        let all = self.channels()?;
        names
            .iter()
            .map(|name| {
                all.iter()
                    .find(|c| &c.name == name)
                    .cloned()
                    .context("missing channel")
            })
            .collect()
    }
    pub fn issue(&self, policy: &V) -> Result<V> {
        let quota = policy["quota"].as_i64().unwrap_or(1000);
        let consumer = policy["consumer"].as_str().unwrap_or("local").trim();
        let rpm = policy["rpm"].as_i64().unwrap_or(60);
        let daily = policy["daily"].as_f64().unwrap_or(0.);
        let models: Vec<String> = match policy.get("models") {
            Some(v) => serde_json::from_value(v.clone())?,
            None => vec![],
        };
        ensure!(
            !consumer.is_empty()
                && consumer.len() <= 128
                && rpm > 0
                && daily >= 0.
                && models.len() <= 256,
            "invalid policy"
        );
        ensure!(quota > 0, "invalid quota");
        let key = format!("vk_lp_{}", hex::encode(random::<32>()?));
        let kid = id()?;
        self.tx(|db| {
            db.execute(
                "INSERT INTO keys(id,digest,remaining) VALUES(?,?,?)",
                params![kid, hash(&key), quota],
            )?;
            db.execute("INSERT INTO policies VALUES(?,?,?,?,?)",params![kid,consumer,json!(models).to_string(),rpm,daily])?;
            let event=json!({"kind":"issued","keyid":kid,"consumer":consumer,"quota":quota,"rpm":rpm,"daily":daily,"models":models});
            db.execute("INSERT INTO events(thread,at,meta) VALUES(NULL,unixepoch(),?)",[event.to_string()])?;
            Ok(json!({"id":kid,"key":key}))
        })
    }
    #[cfg(test)]
    pub fn reserve(&self, key: &str, body: &V) -> Result<Ticket> {
        self.reserve_request(key, body, id()?, "test", &[])
    }
    pub fn reserve_request(
        &self,
        key: &str,
        body: &V,
        request: String,
        endpoint: &str,
        channels: &[Channel],
    ) -> Result<Ticket> {
        let payload = body.to_string();
        let max_output = if endpoint.ends_with("embeddings") {
            0
        } else {
            ["max_completion_tokens", "max_output_tokens", "max_tokens"]
                .iter()
                .filter_map(|k| body[*k].as_u64())
                .max()
                .unwrap_or(4096)
                .saturating_mul(body["n"].as_u64().unwrap_or(1).max(1))
        };
        let ceiling = channels
            .iter()
            .map(|c| c.rates().ceiling(payload.len() as u64, max_output))
            .fold(0., f64::max);
        ensure!(ceiling.is_finite(), "invalid ceiling");
        ensure!(key.starts_with("vk_lp_"), "invalid key");

        let (models,consumer)=self.tx(|db|{
            let kid:String=db.query_row(
                "UPDATE keys SET remaining=remaining-1 WHERE digest=? AND remaining>0 RETURNING id",
                [hash(key)],|r|r.get(0)).optional()?.context("key or quota")?;
            let (consumer,allowed,rpm,daily):(String,String,i64,f64)=db.query_row("SELECT consumer,models,rpm,daily FROM policies WHERE keyid=?",[&kid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.unwrap_or(("local".into(),"[]".into(),0,0.));
            let models:Vec<String>=serde_json::from_str(&allowed)?;
            ensure!(body.is_null() || models.is_empty() || models.iter().any(|m| body["model"]==*m),"model denied");
            if rpm > 0 {
                let recent: i64 = db.query_row(
                    "SELECT count(*) FROM ledger WHERE keyid=? AND started>unixepoch()-60",
                    [&kid], |r| r.get(0))?;
                ensure!(recent < rpm, "rate or budget");
            }
            let hold = (ceiling * 1e9).ceil() as i64;
            if daily > 0. {
                let committed:i64=db.query_row(
                    "SELECT coalesce(sum(CAST(round(1e9*coalesce(details->>'reserved',details->>'cost',0)) AS INTEGER)),0)
                     FROM ledger WHERE keyid=? AND started>=unixepoch('now','start of day')",
                    [&kid], |r| r.get(0))?;
                let limit=(daily*1e9).round() as i64;
                ensure!(committed<limit && hold<=limit-committed,"rate or budget");
            }
            let pending=json!({"reserved":hold as f64/1e9,"request_id":request,"endpoint":endpoint,"consumer":consumer});
            db.execute("INSERT INTO ledger VALUES(?,?,unixepoch(),?)",params![request,kid,pending.to_string()])?;
            if !body.is_null(){db.execute("INSERT INTO samples SELECT id,expires,? FROM keys WHERE id=? AND expires>unixepoch()",params![payload,kid])?;}
            Ok((models,consumer))
        })?;
        Ok(Ticket {
            input_bytes: 0,
            output_bytes: 0,
            models,
            consumer,
            vault: self.clone(),
            request,
            endpoint: endpoint.into(),
            start: Instant::now(),
            stats: Stats::default(),
            finished: false,
        })
    }
    pub fn ticket(&self, id: &str, kind: &str, pending: &V) -> Result<()> {
        let meta = json!({"kind":kind,"ticket":pending["ticket"],"client":pending["client"],"role":pending["role"]});
        self.tx(|db| {
            db.execute(
                "INSERT INTO events(thread,at,meta) VALUES(?,unixepoch(),?)",
                params![id, meta.to_string()],
            )?;
            Ok(())
        })
    }
    pub fn lease(&self, path: &str, thread: &str, writer: &str) -> Result<()> {
        self.tx(|db|{
            let path=path.replace(char::from(92),"/").trim_start_matches("//?/").trim_end_matches('/').to_lowercase();
            let conflicts:bool=db.query_row(
                "SELECT EXISTS(SELECT 1 FROM leases WHERE thread<>? AND
                 (path=? OR instr(path||'/',?||'/')=1 OR instr(?||'/',path||'/')=1))",
                params![thread,path,path,path],|r|r.get(0))?;
            ensure!(!conflicts,"workspace busy");
            db.execute("INSERT INTO leases VALUES(?,?,?) ON CONFLICT(thread) DO UPDATE SET writer=excluded.writer",
                       params![path,thread,writer])?;
            Ok(())
        })
    }
    pub async fn acquire(&self, path: &str, id: &str, writer: &str) -> Result<()> {
        let (path, id, writer) = (path.to_owned(), id.to_owned(), writer.to_owned());
        self.run(move |db| db.lease(&path, &id, &writer)).await
    }
    pub async fn relinquish(&self, id: &str) -> Result<()> {
        let id = id.to_owned();
        self.run(move |db| db.release(&id)).await
    }
    pub fn release(&self, thread: &str) -> Result<()> {
        self.tx(|db| {
            db.execute("DELETE FROM leases WHERE thread=?", [thread])?;
            Ok(())
        })
    }
}
pub struct Ticket {
    pub input_bytes: usize,
    pub output_bytes: usize,
    pub models: Vec<String>,
    consumer: String,
    vault: Vault,
    request: String,
    endpoint: String,
    start: Instant,
    pub stats: Stats,
    pub finished: bool,
}
pub fn breakdown(usage: &V, rates: Rates) -> V {
    let count = |v: &V| v.as_u64().unwrap_or_default();
    let cached = count(&usage["prompt_tokens_details"]["cached_tokens"])
        .max(count(&usage["input_tokens_details"]["cached_tokens"]))
        .max(count(&usage["cached_tokens"]));
    let thinking = count(&usage["completion_tokens_details"]["reasoning_tokens"])
        .max(count(&usage["output_tokens_details"]["reasoning_tokens"]))
        .max(count(&usage["reasoning_tokens"]));
    let output = usage["completion_tokens"]
        .as_u64()
        .unwrap_or(count(&usage["output_tokens"]));
    let input = usage["prompt_tokens"]
        .as_u64()
        .or(usage["input_tokens"].as_u64())
        .unwrap_or_else(|| count(&usage["total_tokens"]).saturating_sub(output));
    // Anthropic reports cache reads and writes outside input_tokens.
    let tokens = [
        input
            .saturating_sub(cached)
            .saturating_add(count(&usage["cache_creation_input_tokens"])),
        output.saturating_sub(thinking),
        cached.saturating_add(count(&usage["cache_read_input_tokens"])),
        thinking,
    ];
    let prices = [rates.input, rates.output, rates.cached, rates.reasoning];
    let costs = std::array::from_fn::<_, 4, _>(|i| tokens[i] as f64 * prices[i] / 1e6);
    json!({"tokens":tokens,"costs":costs,"total":costs.iter().sum::<f64>()})
}
impl Drop for Ticket {
    fn drop(&mut self) {
        if let Ok(m) = self.stats.lock() {
            let ms = self.start.elapsed().as_millis();
            let tokens = m.usage["completion_tokens"]
                .as_u64()
                .or(m.usage["output_tokens"].as_u64())
                .unwrap_or_default();
            let mut v = json!(&*m);
            v["request_id"] = json!(self.request);
            v["endpoint"] = json!(self.endpoint);
            v["consumer"] = json!(self.consumer);
            v["ms"] = json!(ms);
            v["tpot"] =
                json!(ms.saturating_sub(m.ttft) / u128::from(tokens.saturating_sub(1).max(1)));
            if m.usage.is_null() && self.output_bytes > 0 {
                v["usage"] = json!({"estimated":true,"input_tokens":self.input_bytes.div_ceil(4),"output_tokens":self.output_bytes.div_ceil(4)});
            }
            v["billing"] = breakdown(&v["usage"], m.rates);
            v["cost"] = v["billing"]["total"].clone();
            v["hops"] = json!(m.attempts.len().saturating_sub(1));
            if !self.finished && m.status <= 200 {
                v["status"] = json!(499);
            }
            let vault = self.vault.clone();
            let request = self.request.clone();
            let settle = move || {
                if vault
                    .tx(|db| {
                        db.execute(
                            "UPDATE ledger SET details=? WHERE id=?",
                            params![v.to_string(), request],
                        )?;
                        Ok(())
                    })
                    .is_err()
                {
                    eprintln!("ledger write failed");
                }
            };
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(settle);
            } else {
                settle();
            }
        }
    }
}
