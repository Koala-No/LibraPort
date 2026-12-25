use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior, params};
use std::sync::{Arc, Mutex, mpsc};
use tokio::sync::mpsc::{Receiver, Sender};
use tokio::time::{Duration, Instant, timeout_at};

pub(super) enum Write {
    Reserve {
        request: String,
        key: String,
        at: i64,
        details: String,
        sample: Option<(i64, String, tokio::sync::OwnedSemaphorePermit)>,
    },
    Settle {
        request: String,
        details: String,
    },
    Flush(mpsc::Sender<()>),
}

pub(super) fn start(db: Arc<Mutex<Connection>>) -> Result<Sender<Write>> {
    let (sender, receiver) = tokio::sync::mpsc::channel(4096);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    std::thread::Builder::new()
        .name("ledger".into())
        .spawn(move || {
            if runtime.block_on(write_batches(receiver, db)).is_err() {
                // Close admission rather than allowing unaccounted requests.
                eprintln!("ledger writer stopped: persistence failed");
            }
        })?;
    Ok(sender)
}

async fn write_batches(mut queue: Receiver<Write>, db: Arc<Mutex<Connection>>) -> Result<()> {
    let mut batch = Vec::with_capacity(64);
    while let Some(first) = queue.recv().await {
        let deadline = Instant::now() + Duration::from_millis(25);
        batch.push(first);
        while batch.len() < 64 && !matches!(batch.last(), Some(Write::Flush(_))) {
            match timeout_at(deadline, queue.recv()).await {
                Ok(Some(write)) => batch.push(write),
                _ => break,
            }
        }
        let ack = match batch.last() {
            Some(Write::Flush(sender)) => Some(sender.clone()),
            _ => None,
        };
        if ack.is_some() {
            batch.pop();
        }
        if !batch.is_empty() {
            let mut conn = db.lock().ok().context("database unavailable")?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for write in batch.drain(..) {
                match write {
                    Write::Reserve {
                        request,
                        key,
                        at,
                        details,
                        sample,
                    } => {
                        ensure!(
                            tx.prepare_cached(
                                "UPDATE keys SET remaining=remaining-1 WHERE id=? AND remaining>0"
                            )?
                            .execute([&key])?
                                == 1,
                            "quota drift"
                        );
                        tx.prepare_cached("INSERT INTO ledger VALUES(?,?,?,?)")?
                            .execute(params![request, key, at, details])?;
                        if let Some((expires, prompt, _memory)) = sample {
                            tx.prepare_cached(
                                "INSERT INTO samples SELECT ?,?,? WHERE ?>unixepoch()",
                            )?
                            .execute(params![key, expires, prompt, expires])?;
                        }
                    }
                    Write::Settle { request, details } => {
                        ensure!(
                            tx.prepare_cached("UPDATE ledger SET details=? WHERE id=?")?
                                .execute(params![details, request])?
                                == 1,
                            "missing reservation"
                        );
                    }
                    Write::Flush(_) => anyhow::bail!("unexpected barrier"),
                }
            }
            tx.commit()?;
        }
        if let Some(sender) = ack {
            let _ = sender.send(());
        }
    }
    Ok(())
}
