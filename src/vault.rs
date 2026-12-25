use crate::transport::{Channel, Stats};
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
        db.execute_batch("PRAGMA journal_mode=WAL;PRAGMA foreign_keys=ON;
 CREATE TABLE IF NOT EXISTS channels(name TEXT PRIMARY KEY,config TEXT,wrapped BLOB,nonce BLOB,secret BLOB);
 CREATE TABLE IF NOT EXISTS bindings(role TEXT PRIMARY KEY,chain TEXT);
 CREATE TABLE IF NOT EXISTS keys(id TEXT PRIMARY KEY,digest TEXT UNIQUE,remaining INTEGER,expires INTEGER DEFAULT 0);
 CREATE TABLE IF NOT EXISTS samples(keyid TEXT REFERENCES keys(id) ON DELETE CASCADE,expires INTEGER,prompt TEXT);
 CREATE TABLE IF NOT EXISTS ledger(id TEXT PRIMARY KEY,keyid TEXT,started INTEGER,details TEXT);
 CREATE TABLE IF NOT EXISTS leases(path TEXT PRIMARY KEY,thread TEXT UNIQUE,writer TEXT);
 CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY,thread TEXT,at INTEGER,meta TEXT);")?;
        db.execute_batch(include_str!("events.sql"))?;
        Ok(Self(Arc::new(Mutex::new(db)), master(path)?))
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
    pub fn reserve(&self, key: &str, body: &V) -> Result<Ticket> {
        ensure!(key.starts_with("vk_lp_"), "invalid key");
        let request = id()?;
        let (models,consumer)=self.tx(|db|{
            let kid:String=db.query_row(
                "UPDATE keys SET remaining=remaining-1 WHERE digest=? AND remaining>0 RETURNING id",
                [hash(key)],|r|r.get(0)).optional()?.context("key or quota")?;
            let (consumer,allowed,rpm,daily):(String,String,i64,f64)=db.query_row("SELECT consumer,models,rpm,daily FROM policies WHERE keyid=?",[&kid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.unwrap_or(("local".into(),"[]".into(),0,0.));
            let models:Vec<String>=serde_json::from_str(&allowed)?;
            ensure!(body.is_null() || models.is_empty() || models.iter().any(|m| body["model"]==*m),"model denied");
            let (recent,spent,pending):(i64,f64,i64)=db.query_row("SELECT count(*) FILTER(WHERE started>unixepoch()-60),coalesce(sum(details->>'cost') FILTER(WHERE started>=unixepoch('now','start of day')),0),count(*) FILTER(WHERE details='{}') FROM ledger WHERE keyid=?",[&kid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
            ensure!((rpm==0 || recent<rpm) && (daily==0. || spent<daily && pending==0),"rate or budget");
            db.execute("INSERT INTO ledger VALUES(?,?,unixepoch(),'{}')",params![request,kid])?;
            if !body.is_null(){db.execute("INSERT INTO samples SELECT id,expires,? FROM keys WHERE id=? AND expires>unixepoch()",params![body.to_string(),kid])?;}
            Ok((models,consumer))
        })?;
        Ok(Ticket {
            input_bytes: 0,
            output_bytes: 0,
            models,
            consumer,
            vault: self.clone(),
            request,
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
    start: Instant,
    pub stats: Stats,
    pub finished: bool,
}
pub fn cost(usage: &V, price: f64) -> f64 {
    let count = usage["total_tokens"].as_f64().unwrap_or_else(|| {
        [
            "prompt_tokens",
            "completion_tokens",
            "input_tokens",
            "output_tokens",
        ]
        .iter()
        .filter_map(|k| usage[*k].as_f64())
        .sum()
    });
    count * price / 1_000_000.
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
            v["consumer"] = json!(self.consumer);
            v["ms"] = json!(ms);
            v["tpot"] =
                json!(ms.saturating_sub(m.ttft) / u128::from(tokens.saturating_sub(1).max(1)));
            if m.usage.is_null() && self.output_bytes > 0 {
                v["usage"] = json!({"estimated":true,"total_tokens":(self.input_bytes+self.output_bytes).div_ceil(4)});
            }
            v["cost"] = json!(cost(&v["usage"], m.price));
            v["hops"] = json!(m.attempts.len().saturating_sub(1));
            if !self.finished && m.status <= 200 {
                v["status"] = json!(499);
            }
            if self
                .vault
                .tx(|db| {
                    db.execute(
                        "UPDATE ledger SET details=? WHERE id=?",
                        params![v.to_string(), self.request],
                    )?;
                    Ok(())
                })
                .is_err()
            {
                eprintln!("ledger write failed");
            }
        }
    }
}
