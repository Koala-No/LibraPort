use crate::{
    codec::clip,
    host::git,
    room::{Hub, field},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn path(h: &Hub, id: &str) -> Result<PathBuf> {
    ensure!(
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "thread id"
    );
    Ok(h.data.join("worktrees").join(id))
}
fn text(p: &Path) -> Result<&str> {
    let s = p.to_str().context("workspace encoding")?;
    #[cfg(windows)]
    if let Some(short) = s
        .strip_prefix(r"\\?\")
        .filter(|s| s.as_bytes().get(1) == Some(&b':'))
    {
        return Ok(short);
    }
    Ok(s)
}
async fn line(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(git(dir, args, &[]).await?)?
        .trim_end()
        .to_owned())
}

pub async fn create(h: &Hub, id: &str, workspace: &Path) -> Result<PathBuf> {
    let root = std::fs::canonicalize(line(workspace, &["rev-parse", "--show-toplevel"]).await?)?;
    let base = line(&root, &["rev-parse", "--verify", "HEAD"]).await?;
    let tree = path(h, id)?;
    let parent = tree.parent().context("worktrees")?;
    std::fs::create_dir_all(parent)?;
    ensure!(
        parent.canonicalize()? == parent && !tree.try_exists()?,
        "invalid worktree path"
    );
    h.db.tx(|db| {
        db.execute(
            "INSERT INTO worktrees VALUES(?,?,?)",
            [id, text(&root)?, &base],
        )?;
        Ok(())
    })?;
    git(
        &root,
        &["worktree", "add", "--detach", text(&tree)?, &base],
        &[],
    )
    .await?;
    let cwd = tree.join(workspace.strip_prefix(&root)?).canonicalize()?;
    ensure!(cwd.starts_with(&tree), "workspace outside worktree");
    Ok(cwd)
}
fn entry(h: &Hub, id: &str) -> Result<(PathBuf, String)> {
    h.db.tx(|db| {
        Ok(db.query_row(
            "SELECT root,base FROM worktrees WHERE thread=?",
            [id],
            |row| Ok((PathBuf::from(row.get::<_, String>(0)?), row.get(1)?)),
        )?)
    })
}
async fn patch(tree: &Path, base: &str) -> Result<Vec<u8>> {
    // Intent-to-add includes new files without staging their contents in the main index.
    ensure!(
        tree.join(".git").is_file()
            && std::fs::canonicalize(line(tree, &["rev-parse", "--show-toplevel"]).await?)? == tree,
        "invalid Git worktree"
    );
    git(tree, &["add", "-N", "--", "."], &[]).await?;
    git(
        tree,
        &[
            "diff",
            "--binary",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            base,
            "--",
        ],
        &[],
    )
    .await
}
pub async fn snapshot(h: &Hub, id: &str) -> Result<()> {
    let (_, base) = entry(h, id)?;
    let tree = path(h, id)?;
    let status = line(&tree, &["status", "--porcelain", "-uall"]).await?;
    let bytes = patch(&tree, &base).await?;
    let preview = String::from_utf8_lossy(&bytes);
    let data = json!({"status":clip(&status,8192).lines().collect::<Vec<_>>(),"diff":clip(&preview,65536),"truncated":bytes.len()>65536||status.len()>8192});
    h.emit(id, "Git", "diff", &data.to_string())?;
    h.rooms()?.get_mut(id).context("thread")?.patch = Some(crate::vault::digest(&bytes));
    Ok(())
}
pub async fn remove(h: &Hub, id: &str) -> Result<()> {
    let (root, _) = entry(h, id)?;
    let tree = path(h, id)?;
    if tree.try_exists()? {
        ensure!(tree.canonicalize()? == tree, "invalid worktree");
        git(&root, &["worktree", "remove", "--force", text(&tree)?], &[]).await?;
    }
    git(&root, &["worktree", "prune"], &[]).await?;
    h.db.tx(|db| {
        db.execute("DELETE FROM worktrees WHERE thread=?", [id])?;
        Ok(())
    })?;
    if let Some(r) = h.rooms()?.get_mut(id) {
        r.isolated = false;
        r.patch = None;
    }
    Ok(())
}
pub async fn recover(h: &Hub) -> Result<()> {
    for row in
        h.db.rows("SELECT json_object('id',thread) FROM worktrees")?
    {
        if remove(h, field(&row, "id")).await.is_err() {
            eprintln!("Managed worktree cleanup pending")
        }
    }
    Ok(())
}
async fn finish(h: &Hub, id: &str, apply: bool, expected: Option<String>) -> Result<()> {
    if apply {
        let (root, base) = entry(h, id)?;
        let tree = path(h, id)?;
        ensure!(tree.canonicalize()? == tree, "invalid worktree");
        let bytes = patch(&tree, &base).await?;
        ensure!(
            Some(crate::vault::digest(&bytes)) == expected && !bytes.is_empty(),
            "patch changed or empty"
        );
        h.db.lease(text(&root)?, id, "Git")?;
        let result = async {
            git(
                &root,
                &["apply", "--check", "--whitespace=nowarn", "-"],
                &bytes,
            )
            .await?;
            git(&root, &["apply", "--whitespace=nowarn", "-"], &bytes).await
        }
        .await;
        h.db.release(id)?;
        result?;
        h.rooms()?.get_mut(id).context("thread")?.patch = None;
        h.emit(id, "Git", "applied", "补丁已应用")?;
    }
    remove(h, id).await?;
    if !apply {
        h.emit(id, "Git", "discarded", "已移除隔离工作树")?;
    }
    Ok(())
}
pub async fn resolve(h: Hub, id: String, apply: bool) -> Result<Value> {
    // Keep cleanup and lease release running if the console disconnects.
    tokio::spawn(async move {
        let expected = {
            let mut rooms = h.rooms()?;
            let r = rooms.get_mut(&id).context("thread")?;
            ensure!(
                r.isolated && !r.resolving && matches!(r.state.as_str(), "Done" | "NeedsHuman"),
                "unavailable"
            );
            r.resolving = true;
            r.patch.clone()
        };
        let result = finish(&h, &id, apply, expected).await;
        if let Some(r) = h.rooms()?.get_mut(&id) {
            r.resolving = false;
        }
        result.map(|_| json!({"ok":true}))
    })
    .await?
}
