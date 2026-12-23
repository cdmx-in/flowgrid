//! Embeds the built web UI (`web/dist`) into the binary. Without it, as after a plain
//! `cargo build` on a machine with no Node, the server says how to build the UI instead.
//! `FLOWGRID_REQUIRE_UI=1`, set by the Dockerfile, makes a missing UI an error.

use std::fmt::Write as _;
use std::path::PathBuf;

const PLACEHOLDER: &str = "<!doctype html><title>Flowgrid</title><p>This binary was built without \
    the web UI. Run <code>npm ci --ignore-scripts &amp;&amp; npm run build</code> in <code>web/</code>, \
    then <code>cargo build</code> again.</p>";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?);
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    let dist = root.join("web/dist");
    println!("cargo::rerun-if-env-changed=FLOWGRID_REQUIRE_UI");
    // `sqlx::migrate!` embeds the directory, and only a build script makes it notice a new file.
    println!("cargo::rerun-if-changed=migrations");
    // A path that does not exist would make cargo run this every time.
    let watch = ["web/dist", "web", "."]
        .iter()
        .find(|p| root.join(p).exists());
    println!("cargo::rerun-if-changed={}", watch.unwrap_or(&"."));

    let mut names = Vec::new();
    if dist.join("index.html").is_file() {
        names.push("index.html".to_owned());
        for entry in std::fs::read_dir(dist.join("assets"))? {
            let name = entry?.file_name().into_string().map_err(|_| "asset name")?;
            names.push(format!("assets/{name}"));
        }
        names.sort();
    } else if std::env::var_os("FLOWGRID_REQUIRE_UI").is_some() {
        return Err("web/dist is missing: build the UI first".into());
    }
    let mut table = String::from("&[\n");
    for name in &names {
        let path = dist.join(name).display().to_string();
        writeln!(table, "    ({name:?}, include_bytes!({path:?})),")?;
    }
    if names.is_empty() {
        let path = out.join("index.html");
        std::fs::write(&path, PLACEHOLDER)?;
        writeln!(table, "    (\"index.html\", include_bytes!({path:?})),")?;
    }
    table.push(']');
    std::fs::write(out.join("ui_files.rs"), table)?;
    Ok(())
}
