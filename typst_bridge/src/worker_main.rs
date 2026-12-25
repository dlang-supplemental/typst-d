//! Standalone crash-isolated `typst-worker` process.
//! Speaks newline-delimited JSON-RPC over stdin/stdout so a compiler panic
//! or runaway `#while` loop never crashes the host editor UI.
//! Supports `--watch-pid <pid>` to exit automatically if the parent dies.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Value, json};
use typst_bridge::{TYPST_D_BRIDGE_VERSION, TypstSession, latex, symbols};

#[derive(Debug, Deserialize)]
struct Request {
    #[serde(default)]
    id: u64,
    cmd: String,
    #[serde(default)]
    params: Value,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut watch_pid: Option<u32> = None;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--version" || args[i] == "-V" {
            println!("{TYPST_D_BRIDGE_VERSION}");
            return;
        }
        if args[i] == "--watch-pid" && i + 1 < args.len() {
            watch_pid = args[i + 1].parse::<u32>().ok();
            i += 2;
            continue;
        }
        i += 1;
    }

    let stop = Arc::new(AtomicBool::new(false));
    if let Some(pid) = watch_pid {
        let stop_flag = stop.clone();
        std::thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                if !process_alive(pid) {
                    std::process::exit(0);
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
    }

    let mut session = TypstSession::new(None, None);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Request = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                let _ = writeln!(
                    out,
                    "{}",
                    json!({ "id": 0, "ok": false, "error": format!("bad json: {e}") })
                );
                let _ = out.flush();
                continue;
            }
        };

        let should_exit = req.cmd == "shutdown";
        let resp = handle_cmd(&mut session, &req);
        let _ = writeln!(out, "{resp}");
        let _ = out.flush();

        if should_exit {
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
}

fn handle_cmd(session: &mut TypstSession, req: &Request) -> Value {
    let id = req.id;
    let p = &req.params;
    match req.cmd.as_str() {
        "ping" => json!({ "id": id, "ok": true, "version": TYPST_D_BRIDGE_VERSION }),
        "shutdown" => json!({ "id": id, "ok": true }),
        "init" => {
            let root = p
                .get("rootDir")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            session.set_root_dir(root);
            json!({ "id": id, "ok": true })
        }
        "set_source" => {
            let rel = p.get("relPath").and_then(|v| v.as_str()).unwrap_or("main.typ");
            let text = p.get("text").and_then(|v| v.as_str()).unwrap_or("");
            session.set_source(rel, text.to_string());
            json!({ "id": id, "ok": true })
        }
        "clear_overlays" => {
            session.clear_overlays();
            json!({ "id": id, "ok": true })
        }
        "compile" => {
            let main = p.get("main").and_then(|v| v.as_str()).unwrap_or("main.typ");
            match session.compile(main) {
                Ok(rep) => json!({ "id": id, "ok": true, "result": rep }),
                Err(e) => json!({ "id": id, "ok": false, "error": e }),
            }
        }
        "render_page_rgba" => {
            let page = p.get("page").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let ppi = p.get("ppi").and_then(|v| v.as_f64()).unwrap_or(96.0) as f32;
            match session.render_page_rgba(page, ppi) {
                Ok((w, h, rgba)) => {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(rgba);
                    json!({ "id": id, "ok": true, "width": w, "height": h, "rgbaBase64": b64 })
                }
                Err(e) => json!({ "id": id, "ok": false, "error": e }),
            }
        }
        "render_page_svg" => {
            let page = p.get("page").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            match session.render_page_svg(page) {
                Ok(svg) => json!({ "id": id, "ok": true, "svg": svg }),
                Err(e) => json!({ "id": id, "ok": false, "error": e }),
            }
        }
        "export_pdf" => match session.export_pdf() {
            Ok(bytes) => {
                if let Some(out_path) = p.get("outPath").and_then(|v| v.as_str()) {
                    if let Err(e) = std::fs::write(out_path, &bytes) {
                        return json!({ "id": id, "ok": false, "error": e.to_string() });
                    }
                    return json!({ "id": id, "ok": true, "bytes": bytes.len(), "outPath": out_path });
                }
                let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                json!({ "id": id, "ok": true, "pdfBase64": b64 })
            }
            Err(e) => json!({ "id": id, "ok": false, "error": e }),
        },
        "hit_test" => {
            let page = p.get("page").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let x = p.get("xPt").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let y = p.get("yPt").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let hit = session.hit_test(page, x, y);
            json!({ "id": id, "ok": true, "result": hit })
        }
        "jump_from_cursor" => {
            let rel = p.get("relPath").and_then(|v| v.as_str()).unwrap_or("main.typ");
            let off = p.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let jump = session.jump_from_cursor(rel, off);
            json!({ "id": id, "ok": true, "result": jump })
        }
        "patch_span" => {
            let rel = p.get("relPath").and_then(|v| v.as_str()).unwrap_or("main.typ");
            let start = p.get("spanStart").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let end = p.get("spanEnd").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let rep = p.get("replacement").and_then(|v| v.as_str()).unwrap_or("");
            let verify = p.get("verifyCompile").and_then(|v| v.as_bool()).unwrap_or(true);
            let out = session.patch_span(rel, start, end, rep, verify);
            json!({ "id": id, "ok": true, "result": out })
        }
        "symbols" => {
            let items = symbols::build_catalog();
            json!({ "id": id, "ok": true, "result": items })
        }
        "latex_to_typst" => {
            let input = p.get("latex").and_then(|v| v.as_str()).unwrap_or("");
            json!({ "id": id, "ok": true, "result": latex::latex_to_typst(input) })
        }
        other => json!({ "id": id, "ok": false, "error": format!("unknown cmd: {other}") }),
    }
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
        fn WaitForSingleObject(handle: *mut std::ffi::c_void, ms: u32) -> u32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_TIMEOUT: u32 = 0x0000_0102;
    unsafe {
        let h = OpenProcess(SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return false;
        }
        let alive = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
        CloseHandle(h);
        alive
    }
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    unsafe { kill(pid as i32, 0) == 0 }
}
