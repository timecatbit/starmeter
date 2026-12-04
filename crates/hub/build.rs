//! Embeds the built Svelte web UI (`../../app/ui/dist`) and brand SVG logos (`../../assets/logos`) directly into the
//! `starmeter-hub` binary at compile time so the Hub serves the exact same Starmeter web UI (`PhoneStage`) with zero
//! external runtime asset files. When `app/ui/dist` is absent (e.g. a bare `cargo test` without running `npm build`),
//! emits a small fallback page instead of failing compilation.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn mime_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "json" => "application/json; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_files(root, &path, out);
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let web_path = format!("/{}", rel.to_string_lossy().replace('\\', "/"));
            out.push((web_path, path));
        }
    }
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist_dir = manifest_dir.join("../../app/ui/dist");
    let logos_dir = manifest_dir.join("../../assets/logos");

    // Only register rerun-if-changed on paths that actually exist so a bare `cargo test` checkout without
    // `app/ui/dist` does not force Cargo to re-run build.rs on every build (`HUB-15`).
    if dist_dir.exists() {
        println!("cargo:rerun-if-changed={}", dist_dir.display());
    } else {
        println!("cargo:rerun-if-changed={}", manifest_dir.join("../../app/ui").display());
    }
    if logos_dir.exists() {
        println!("cargo:rerun-if-changed={}", logos_dir.display());
    }

    let mut ui_files = Vec::new();
    if dist_dir.join("index.html").is_file() {
        collect_files(&dist_dir, &dist_dir, &mut ui_files);
    }

    let mut logo_files = Vec::new();
    let deepseek_logo = manifest_dir.join("../../assets/deepseek-logo.svg");
    if deepseek_logo.is_file() {
        logo_files.push(("deepseek.svg".to_string(), deepseek_logo));
    }
    if let Ok(entries) = fs::read_dir(&logos_dir) {
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.extension().and_then(|e| e.to_str()) == Some("svg")
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
            {
                logo_files.push((name.to_string(), path));
            }
        }
    }

    let mut code = String::new();
    if ui_files.is_empty() {
        // Avoid `match path { _ => None }` which trips `clippy::match_single_binding` on clean checkouts (`HUB-15`).
        code.push_str("pub fn ui_asset(_path: &str) -> Option<(&'static str, &'static [u8])> {\n    None\n}\n\n");
    } else {
        code.push_str("pub fn ui_asset(path: &str) -> Option<(&'static str, &'static [u8])> {\n");
        code.push_str("    match path {\n");
        for (web_path, disk_path) in &ui_files {
            let abs = fs::canonicalize(disk_path).unwrap_or_else(|_| disk_path.clone());
            let mime = mime_for(disk_path);
            println!("cargo:rerun-if-changed={}", abs.display());
            code.push_str(&format!(
                "        {:?} => Some(({:?}, include_bytes!({:?}))),\n",
                web_path,
                mime,
                abs.to_string_lossy()
            ));
        }
        code.push_str("        _ => None,\n    }\n}\n\n");
    }

    if logo_files.is_empty() {
        code.push_str("pub fn logo_svg(_name: &str) -> Option<&'static [u8]> {\n    None\n}\n");
    } else {
        code.push_str("pub fn logo_svg(name: &str) -> Option<&'static [u8]> {\n");
        code.push_str("    match name {\n");
        for (name, disk_path) in &logo_files {
            let abs = fs::canonicalize(disk_path).unwrap_or_else(|_| disk_path.clone());
            println!("cargo:rerun-if-changed={}", abs.display());
            code.push_str(&format!("        {:?} => Some(include_bytes!({:?})),\n", name, abs.to_string_lossy()));
        }
        code.push_str("        _ => None,\n    }\n}\n");
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out_dir.join("embedded_assets.rs"), code).expect("write embedded_assets.rs");
}
