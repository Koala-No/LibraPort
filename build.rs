use std::{env, fs, io, path::Path};

fn assets(root: &Path, dir: &Path, code: &mut String) -> io::Result<()> {
    for item in fs::read_dir(dir)? {
        let item = item?;
        let path = item.path();
        if item.file_type()?.is_dir() {
            assets(root, &path, code)?;
        } else if item.file_type()?.is_file() {
            let name = path
                .strip_prefix(root)
                .map_err(io::Error::other)?
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            let mime = match path.extension().and_then(|s| s.to_str()) {
                Some("html") => "text/html; charset=utf-8",
                Some("js" | "mjs") => "text/javascript; charset=utf-8",
                Some("css") => "text/css; charset=utf-8",
                Some("svg") => "image/svg+xml",
                Some("png") => "image/png",
                Some("woff2") => "font/woff2",
                Some("json") => "application/json",
                _ => "application/octet-stream",
            };
            code.push_str(&format!(
                "({:?}, {:?}, include_bytes!({:?})),\n",
                format!("/{name}"),
                mime,
                path.canonicalize()?
            ));
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=web/dist");
    let root = Path::new("web/dist");
    let mut code = String::from("&[\n");
    if root.join("index.html").is_file() {
        assets(root, root, &mut code)?;
    }
    code.push(']');
    let out = env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing OUT_DIR"))?;
    fs::write(Path::new(&out).join("assets.rs"), code)
}
