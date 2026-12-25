use super::{Channel, Vault};
use anyhow::{Context, Result};
use rusqlite::Connection;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

#[derive(Default)]
pub struct Routes {
    pub channels: Vec<Channel>,
    pub bindings: HashMap<String, Vec<String>>,
    pub strategies: HashMap<String, String>,
}
impl Routes {
    pub fn chain(&self, role: &str) -> Result<Vec<Channel>> {
        self.bindings
            .get(role)
            .context("missing binding")?
            .iter()
            .map(|name| {
                self.channels
                    .iter()
                    .find(|c| &c.name == name)
                    .cloned()
                    .context("missing channel")
            })
            .collect()
    }
}

pub(super) struct Policy {
    pub id: String,
    pub remaining: i64,
    pub expires: i64,
    pub consumer: String,
    pub models: Vec<String>,
    pub rpm: i64,
    pub limit: Option<i64>,
    pub recent: VecDeque<i64>,
    pub day: i64,
    pub spent: i64,
}

pub(super) struct Live {
    pub routes: Arc<Routes>,
    pub keys: HashMap<String, Policy>,
    pub sample_bytes: Arc<tokio::sync::Semaphore>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            routes: Arc::default(),
            keys: HashMap::new(),
            sample_bytes: Arc::new(tokio::sync::Semaphore::new(32 * 1024 * 1024)),
        }
    }
}

impl Vault {
    pub(super) fn load(&self, db: &Connection) -> Result<Live> {
        let mut routes = Routes {
            channels: self.decrypt(db)?,
            ..Default::default()
        };
        let mut stmt = db.prepare("SELECT role,chain FROM bindings")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            routes.bindings.insert(
                row.get(0)?,
                serde_json::from_str(&row.get::<_, String>(1)?)?,
            );
        }
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version >= 4 {
            let mut stmt = db.prepare("SELECT role,strategy FROM strategies")?;
            for pair in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
                let (role, strategy) = pair?;
                routes.strategies.insert(role, strategy);
            }
        }
        let mut live = Live {
            routes: Arc::new(routes),
            ..Default::default()
        };
        if db.is_readonly("main")? {
            return Ok(live);
        }
        let now = super::now()?;
        let mut stmt=db.prepare("SELECT digest,id,remaining,expires,coalesce(consumer,'local'),coalesce(models,'[]'),coalesce(rpm,0),coalesce(daily,0) FROM keys LEFT JOIN policies ON keyid=id")?;
        let mut rows = stmt.query([])?;
        let mut recent =
            db.prepare("SELECT started FROM ledger WHERE keyid=? AND started>? ORDER BY started")?;
        let mut spent=db.prepare("SELECT coalesce(sum(CAST(round(1e9*coalesce(details->>'reserved',details->>'cost',0)) AS INTEGER)),0) FROM ledger WHERE keyid=? AND started>=?")?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(1)?;
            let day = now / 86400;
            let rpm: i64 = row.get(6)?;
            let daily = row.get::<_, f64>(7)?;
            let limit = (daily > 0.).then_some((daily * 1e9).round() as i64);
            let mut times = VecDeque::new();
            if rpm > 0 {
                for t in recent.query_map(rusqlite::params![id, now - 60], |r| r.get(0))? {
                    times.push_back(t?);
                }
            }
            let committed = if limit.is_some() {
                spent.query_row(rusqlite::params![id, day * 86400], |r| r.get(0))?
            } else {
                0
            };
            live.keys.insert(
                row.get(0)?,
                Policy {
                    id,
                    remaining: row.get(2)?,
                    expires: row.get(3)?,
                    consumer: row.get(4)?,
                    models: serde_json::from_str(&row.get::<_, String>(5)?)?,
                    rpm,
                    limit,
                    recent: times,
                    day,
                    spent: committed,
                },
            );
        }
        Ok(live)
    }
}
