//! C ABI bridge exposing Typst 0.15 compilation, RGBA/SVG/PDF rendering,
//! click-to-source hit-testing, cursor-to-page jumps, syntax-safe span patching,
//! `codex::SYM` symbol catalog, and deterministic LaTeX-to-Typst math conversion.

pub mod index;
pub mod latex;
pub mod symbols;
pub mod world;

use std::collections::HashMap;
use std::ffi::{CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::ptr;
use std::slice;
use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;
use typst::syntax::{DiagSpanKind, LinkedNode, SyntaxKind};
use typst_layout::PagedDocument;

use crate::index::{HitTestResult, hit_test_page};
use crate::world::{BridgeWorld, VfsFreeCb, VfsHook, VfsReadCb, c_str_to_string, line_col_at, make_file_id, normalize_rel, shared_fonts};

pub const TYPST_D_BRIDGE_VERSION: &str = "0.1.0+typst.0.15.1";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageMetrics {
    pub width_pt: f64,
    pub height_pt: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticItem {
    pub severity: &'static str,
    pub file: String,
    pub line: usize,
    pub col: usize,
    pub span_start: usize,
    pub span_end: usize,
    pub message: String,
    pub hints: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineEntry {
    pub level: usize,
    pub title: String,
    pub file: String,
    pub line: usize,
    pub span_start: usize,
    pub span_end: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelEntry {
    pub name: String,
    pub file: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompileReport {
    pub ok: bool,
    pub page_count: usize,
    pub compile_ms: u64,
    pub pages: Vec<PageMetrics>,
    pub diagnostics: Vec<DiagnosticItem>,
    pub outline: Vec<OutlineEntry>,
    pub labels: Vec<LabelEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JumpTarget {
    pub matched: bool,
    pub page: usize,
    pub x_pt: f64,
    pub y_pt: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchOutcome {
    pub ok: bool,
    pub rolled_back: bool,
    pub new_source: String,
    pub error: String,
}

pub struct TypstSession {
    pub root_dir: Option<PathBuf>,
    pub overlays: HashMap<String, String>,
    pub vfs: Option<VfsHook>,
    pub last_world: Option<Arc<BridgeWorld>>,
    pub last_doc: Option<Arc<PagedDocument>>,
    pub last_main_rel: String,
}

impl TypstSession {
    pub fn new(root_dir: Option<PathBuf>, vfs: Option<VfsHook>) -> Self {
        Self {
            root_dir,
            overlays: HashMap::new(),
            vfs,
            last_world: None,
            last_doc: None,
            last_main_rel: String::new(),
        }
    }

    pub fn set_root_dir(&mut self, root_dir: Option<PathBuf>) {
        self.root_dir = root_dir;
    }

    pub fn set_source(&mut self, rel_path: &str, text: String) {
        self.overlays.insert(normalize_rel(rel_path), text);
    }

    pub fn clear_overlays(&mut self) {
        self.overlays.clear();
    }

    pub fn compile(&mut self, main_rel: &str) -> Result<CompileReport, String> {
        let norm_main = normalize_rel(main_rel);
        let t0 = Instant::now();
        let fonts = shared_fonts();
        let world = Arc::new(BridgeWorld::new(
            self.root_dir.clone(),
            &norm_main,
            Arc::new(self.overlays.clone()),
            self.vfs,
            fonts,
        )?);
        let warned = typst::compile::<PagedDocument>(&*world);
        let compile_ms = t0.elapsed().as_millis() as u64;

        let mut diagnostics = Vec::new();
        for w in warned.warnings {
            diagnostics.push(convert_diag(&world, w));
        }

        let (ok, page_count, pages, doc_opt) = match warned.output {
            Ok(doc) => {
                let pages: Vec<PageMetrics> = doc
                    .pages()
                    .iter()
                    .map(|p| PageMetrics {
                        width_pt: p.frame.width().to_pt(),
                        height_pt: p.frame.height().to_pt(),
                    })
                    .collect();
                let count = pages.len();
                (true, count, pages, Some(Arc::new(doc)))
            }
            Err(errs) => {
                for e in errs {
                    diagnostics.push(convert_diag(&world, e));
                }
                (false, 0, Vec::new(), None)
            }
        };

        let (outline, labels) = extract_outline_and_labels(&world, &norm_main);

        self.last_main_rel = norm_main;
        self.last_world = Some(world);
        if doc_opt.is_some() {
            self.last_doc = doc_opt;
        }

        Ok(CompileReport {
            ok,
            page_count,
            compile_ms,
            pages,
            diagnostics,
            outline,
            labels,
        })
    }

    /// Renders `page_index` to unpremultiplied RGBA8 pixels (matches `dew`'s `DisplayList.imageBlit`).
    pub fn render_page_rgba(&self, page_index: usize, ppi: f32) -> Result<(u32, u32, Vec<u8>), String> {
        let doc = self.last_doc.as_ref().ok_or("no compiled document")?;
        let page = doc
            .pages()
            .get(page_index)
            .ok_or_else(|| format!("page index {page_index} out of range"))?;
        let scale = (ppi.max(18.0) / 72.0).min(8.0);
        let opts = typst_render::RenderOptions {
            pixel_per_pt: typst::utils::Scalar::new(scale as f64),
            render_bleed: false,
        };
        let pixmap = typst_render::render(page, &opts);
        let w = pixmap.width();
        let h = pixmap.height();
        let mut rgba = pixmap.take();
        // Convert premultiplied RGBA -> straight/unpremultiplied RGBA8 for dew.
        for px in rgba.chunks_exact_mut(4) {
            let a = px[3];
            if a > 0 && a < 255 {
                let af = a as f32 / 255.0;
                px[0] = ((px[0] as f32 / af).round()).clamp(0.0, 255.0) as u8;
                px[1] = ((px[1] as f32 / af).round()).clamp(0.0, 255.0) as u8;
                px[2] = ((px[2] as f32 / af).round()).clamp(0.0, 255.0) as u8;
            }
        }
        Ok((w, h, rgba))
    }

    pub fn render_page_svg(&self, page_index: usize) -> Result<String, String> {
        let doc = self.last_doc.as_ref().ok_or("no compiled document")?;
        let page = doc
            .pages()
            .get(page_index)
            .ok_or_else(|| format!("page index {page_index} out of range"))?;
        Ok(typst_svg::svg(page, &Default::default()))
    }

    pub fn export_pdf(&self) -> Result<Vec<u8>, String> {
        let doc = self.last_doc.as_ref().ok_or("no compiled document")?;
        typst_pdf::pdf(doc, &typst_pdf::PdfOptions::default())
            .map_err(|errs| errs.iter().map(|e| e.message.to_string()).collect::<Vec<_>>().join(" / "))
    }

    pub fn hit_test(&self, page_index: usize, x_pt: f64, y_pt: f64) -> HitTestResult {
        let (Some(world), Some(doc)) = (&self.last_world, &self.last_doc) else {
            return HitTestResult::miss();
        };
        hit_test_page(world, doc, page_index, x_pt, y_pt)
    }

    pub fn jump_from_cursor(&self, rel_path: &str, byte_offset: usize) -> JumpTarget {
        let (Some(world), Some(doc)) = (&self.last_world, &self.last_doc) else {
            return JumpTarget {
                matched: false,
                page: 0,
                x_pt: 0.0,
                y_pt: 0.0,
            };
        };
        let Ok(id) = make_file_id(rel_path) else {
            return JumpTarget {
                matched: false,
                page: 0,
                x_pt: 0.0,
                y_pt: 0.0,
            };
        };
        let Ok(src) = typst::World::source(&**world, id) else {
            return JumpTarget {
                matched: false,
                page: 0,
                x_pt: 0.0,
                y_pt: 0.0,
            };
        };
        let clamped = byte_offset.min(src.text().len());
        if let Some(pos) = typst_ide::jump_from_cursor(&**doc, &src, clamped).first() {
            return JumpTarget {
                matched: true,
                page: pos.page.get() - 1,
                x_pt: pos.point.x.to_pt(),
                y_pt: pos.point.y.to_pt(),
            };
        }
        JumpTarget {
            matched: false,
            page: 0,
            x_pt: 0.0,
            y_pt: 0.0,
        }
    }

    /// Syntax-safe span patch with optional trial compile & automatic rollback.
    pub fn patch_span(
        &mut self,
        rel_path: &str,
        span_start: usize,
        span_end: usize,
        replacement: &str,
        verify_compile: bool,
    ) -> PatchOutcome {
        let norm = normalize_rel(rel_path);
        let original = self
            .overlays
            .get(&norm)
            .cloned()
            .or_else(|| self.last_world.as_ref().and_then(|w| w.read_rel_text(&norm)))
            .or_else(|| {
                self.root_dir
                    .as_ref()
                    .and_then(|r| std::fs::read_to_string(r.join(&norm)).ok())
            });
        let Some(orig) = original else {
            return PatchOutcome {
                ok: false,
                rolled_back: false,
                new_source: String::new(),
                error: format!("source file not found: {norm}"),
            };
        };
        if span_start > span_end
            || span_end > orig.len()
            || !orig.is_char_boundary(span_start)
            || !orig.is_char_boundary(span_end)
        {
            return PatchOutcome {
                ok: false,
                rolled_back: true,
                new_source: orig,
                error: "span bounds invalid or not on UTF-8 boundary".to_string(),
            };
        }

        let mut candidate = String::with_capacity(orig.len() + replacement.len());
        candidate.push_str(&orig[..span_start]);
        candidate.push_str(replacement);
        candidate.push_str(&orig[span_end..]);

        let parsed = typst_syntax::parse(&candidate);
        let (parse_errs, _) = parsed.errors_and_warnings();
        if !parse_errs.is_empty() {
            return PatchOutcome {
                ok: false,
                rolled_back: true,
                new_source: orig,
                error: parse_errs[0].message.to_string(),
            };
        }

        if verify_compile {
            let prev = self.overlays.insert(norm.clone(), candidate.clone());
            let target_main = if self.last_main_rel.is_empty() {
                norm.clone()
            } else {
                self.last_main_rel.clone()
            };
            match self.compile(&target_main) {
                Ok(report) if report.ok => PatchOutcome {
                    ok: true,
                    rolled_back: false,
                    new_source: candidate,
                    error: String::new(),
                },
                Ok(report) => {
                    match prev {
                        Some(p) => {
                            self.overlays.insert(norm, p);
                        }
                        None => {
                            self.overlays.remove(&norm);
                        }
                    }
                    let msg = report
                        .diagnostics
                        .iter()
                        .find(|d| d.severity == "error")
                        .map(|d| d.message.clone())
                        .unwrap_or_else(|| "compile failed after edit".to_string());
                    PatchOutcome {
                        ok: false,
                        rolled_back: true,
                        new_source: orig,
                        error: msg,
                    }
                }
                Err(e) => {
                    match prev {
                        Some(p) => {
                            self.overlays.insert(norm, p);
                        }
                        None => {
                            self.overlays.remove(&norm);
                        }
                    }
                    PatchOutcome {
                        ok: false,
                        rolled_back: true,
                        new_source: orig,
                        error: e,
                    }
                }
            }
        } else {
            self.overlays.insert(norm, candidate.clone());
            PatchOutcome {
                ok: true,
                rolled_back: false,
                new_source: candidate,
                error: String::new(),
            }
        }
    }
}

fn convert_diag(world: &BridgeWorld, diag: typst::diag::SourceDiagnostic) -> DiagnosticItem {
    let severity = match diag.severity {
        typst::diag::Severity::Error => "error",
        typst::diag::Severity::Warning => "warning",
    };
    let (file, span_start, span_end, line, col) = match diag.span.get() {
        DiagSpanKind::Detached => (String::new(), 0, 0, 0, 0),
        DiagSpanKind::Number { id, .. } | DiagSpanKind::Range { id, .. } => {
            let file = world.file_rel_path(id);
            let range = typst::WorldExt::range(world, diag.span).unwrap_or(0..0);
            let (line, col) = world
                .read_text(id)
                .map(|t| line_col_at(&t, range.start))
                .unwrap_or((0, 0));
            (file, range.start, range.end, line, col)
        }
    };
    DiagnosticItem {
        severity,
        file,
        line,
        col,
        span_start,
        span_end,
        message: diag.message.to_string(),
        hints: diag.hints.iter().map(|h| h.v.to_string()).collect(),
    }
}

fn extract_outline_and_labels(world: &BridgeWorld, rel_path: &str) -> (Vec<OutlineEntry>, Vec<LabelEntry>) {
    let mut outline = Vec::new();
    let mut labels = Vec::new();
    let Ok(id) = make_file_id(rel_path) else {
        return (outline, labels);
    };
    let Ok(src) = typst::World::source(world, id) else {
        return (outline, labels);
    };
    let text = src.text();
    let root = LinkedNode::new(src.root());
    walk_syntax(&root, text, rel_path, &mut outline, &mut labels);
    (outline, labels)
}

fn walk_syntax(
    node: &LinkedNode,
    text: &str,
    rel_path: &str,
    outline: &mut Vec<OutlineEntry>,
    labels: &mut Vec<LabelEntry>,
) {
    match node.kind() {
        SyntaxKind::Heading => {
            let range = node.range();
            let raw = text.get(range.clone()).unwrap_or_default().trim();
            let level = raw.bytes().take_while(|&b| b == b'=').count().max(1);
            let title = raw.trim_start_matches('=').trim().to_string();
            let (line, _) = line_col_at(text, range.start);
            outline.push(OutlineEntry {
                level,
                title,
                file: rel_path.to_string(),
                line,
                span_start: range.start,
                span_end: range.end,
            });
        }
        SyntaxKind::Label => {
            let range = node.range();
            let raw = text
                .get(range.clone())
                .unwrap_or_default()
                .trim_matches(|c| c == '<' || c == '>')
                .to_string();
            let (line, _) = line_col_at(text, range.start);
            labels.push(LabelEntry {
                name: raw,
                file: rel_path.to_string(),
                line,
            });
        }
        _ => {}
    }
    for child in node.children() {
        walk_syntax(&child, text, rel_path, outline, labels);
    }
}

fn alloc_bytes(data: Vec<u8>, out_ptr: *mut *mut u8, out_len: *mut usize) {
    unsafe {
        if !out_len.is_null() {
            *out_len = data.len();
        }
        if !out_ptr.is_null() {
            let mut boxed = data.into_boxed_slice();
            *out_ptr = boxed.as_mut_ptr();
            std::mem::forget(boxed);
        }
    }
}

fn alloc_json<T: Serialize>(value: &T, out_ptr: *mut *mut u8, out_len: *mut usize) -> i32 {
    match serde_json::to_vec(value) {
        Ok(bytes) => {
            alloc_bytes(bytes, out_ptr, out_len);
            0
        }
        Err(_) => -1,
    }
}

// ============================================================================
// C ABI Exports
// ============================================================================

#[unsafe(no_mangle)]
pub extern "C" fn typst_d_version() -> *const c_char {
    static VER: std::sync::OnceLock<CString> = std::sync::OnceLock::new();
    VER.get_or_init(|| CString::new(TYPST_D_BRIDGE_VERSION).unwrap())
        .as_ptr()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_free_bytes(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    unsafe {
        let _ = Box::from_raw(slice::from_raw_parts_mut(ptr, len));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_session_new(
    root_dir: *const c_char,
    vfs_read_cb: VfsReadCb,
    vfs_free_cb: VfsFreeCb,
    vfs_user_data: *mut c_void,
) -> *mut TypstSession {
    let res = catch_unwind(AssertUnwindSafe(|| {
        let root = c_str_to_string(root_dir)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let vfs = if vfs_read_cb.is_some() {
            Some(VfsHook {
                read_cb: vfs_read_cb,
                free_cb: vfs_free_cb,
                user_data: vfs_user_data as usize,
            })
        } else {
            None
        };
        Box::into_raw(Box::new(TypstSession::new(root, vfs)))
    }));
    res.unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_session_free(session: *mut TypstSession) {
    if !session.is_null() {
        unsafe {
            let _ = Box::from_raw(session);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_session_set_root(
    session: *mut TypstSession,
    root_dir: *const c_char,
) -> i32 {
    if session.is_null() {
        return -1;
    }
    let root = c_str_to_string(root_dir)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    unsafe { (*session).set_root_dir(root) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_session_set_source(
    session: *mut TypstSession,
    rel_path: *const c_char,
    utf8_ptr: *const u8,
    utf8_len: usize,
) -> i32 {
    if session.is_null() || rel_path.is_null() {
        return -1;
    }
    let Some(rel) = c_str_to_string(rel_path) else {
        return -2;
    };
    let bytes = if utf8_ptr.is_null() || utf8_len == 0 {
        &[][..]
    } else {
        unsafe { slice::from_raw_parts(utf8_ptr, utf8_len) }
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return -3;
    };
    unsafe { (*session).set_source(&rel, text.to_string()) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_session_clear_overlays(session: *mut TypstSession) {
    if !session.is_null() {
        unsafe { (*session).clear_overlays() };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_compile(
    session: *mut TypstSession,
    main_rel_path: *const c_char,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    if session.is_null() || main_rel_path.is_null() || out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    let res = catch_unwind(AssertUnwindSafe(|| {
        let rel = c_str_to_string(main_rel_path).ok_or_else(|| "invalid main path".to_string())?;
        unsafe { (*session).compile(&rel) }
    }));
    match res {
        Ok(Ok(report)) => alloc_json(&report, out_ptr, out_len),
        Ok(Err(msg)) => {
            let err_rep = CompileReport {
                ok: false,
                page_count: 0,
                compile_ms: 0,
                pages: Vec::new(),
                diagnostics: vec![DiagnosticItem {
                    severity: "error",
                    file: String::new(),
                    line: 0,
                    col: 0,
                    span_start: 0,
                    span_end: 0,
                    message: msg,
                    hints: Vec::new(),
                }],
                outline: Vec::new(),
                labels: Vec::new(),
            };
            alloc_json(&err_rep, out_ptr, out_len);
            1
        }
        Err(_) => -2,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_render_page_rgba(
    session: *mut TypstSession,
    page_index: usize,
    ppi: f32,
    out_w: *mut u32,
    out_h: *mut u32,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    if session.is_null() || out_w.is_null() || out_h.is_null() || out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    let res = catch_unwind(AssertUnwindSafe(|| unsafe {
        (*session).render_page_rgba(page_index, ppi)
    }));
    match res {
        Ok(Ok((w, h, rgba))) => {
            unsafe {
                *out_w = w;
                *out_h = h;
            }
            alloc_bytes(rgba, out_ptr, out_len);
            0
        }
        Ok(Err(_)) => 1,
        Err(_) => -2,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_render_page_svg(
    session: *mut TypstSession,
    page_index: usize,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    if session.is_null() || out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    let res = catch_unwind(AssertUnwindSafe(|| unsafe {
        (*session).render_page_svg(page_index)
    }));
    match res {
        Ok(Ok(svg)) => {
            alloc_bytes(svg.into_bytes(), out_ptr, out_len);
            0
        }
        Ok(Err(_)) => 1,
        Err(_) => -2,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_export_pdf(
    session: *mut TypstSession,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    if session.is_null() || out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    let res = catch_unwind(AssertUnwindSafe(|| unsafe { (*session).export_pdf() }));
    match res {
        Ok(Ok(pdf)) => {
            alloc_bytes(pdf, out_ptr, out_len);
            0
        }
        Ok(Err(msg)) => {
            alloc_bytes(msg.into_bytes(), out_ptr, out_len);
            1
        }
        Err(_) => -2,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_hit_test(
    session: *mut TypstSession,
    page_index: usize,
    x_pt: f64,
    y_pt: f64,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    if session.is_null() || out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    let res = catch_unwind(AssertUnwindSafe(|| unsafe {
        (*session).hit_test(page_index, x_pt, y_pt)
    }));
    match res {
        Ok(hit) => alloc_json(&hit, out_ptr, out_len),
        Err(_) => -2,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_jump_from_cursor(
    session: *mut TypstSession,
    rel_path: *const c_char,
    byte_offset: usize,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    if session.is_null() || rel_path.is_null() || out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    let Some(rel) = c_str_to_string(rel_path) else {
        return -2;
    };
    let res = catch_unwind(AssertUnwindSafe(|| unsafe {
        (*session).jump_from_cursor(&rel, byte_offset)
    }));
    match res {
        Ok(jump) => alloc_json(&jump, out_ptr, out_len),
        Err(_) => -2,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_patch_span(
    session: *mut TypstSession,
    rel_path: *const c_char,
    span_start: usize,
    span_end: usize,
    replacement_ptr: *const u8,
    replacement_len: usize,
    verify_compile: i32,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    if session.is_null() || rel_path.is_null() || out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    let Some(rel) = c_str_to_string(rel_path) else {
        return -2;
    };
    let bytes = if replacement_ptr.is_null() || replacement_len == 0 {
        &[][..]
    } else {
        unsafe { slice::from_raw_parts(replacement_ptr, replacement_len) }
    };
    let Ok(rep) = std::str::from_utf8(bytes) else {
        return -3;
    };
    let res = catch_unwind(AssertUnwindSafe(|| unsafe {
        (*session).patch_span(&rel, span_start, span_end, rep, verify_compile != 0)
    }));
    match res {
        Ok(outcome) => {
            let code = if outcome.ok { 0 } else { 1 };
            alloc_json(&outcome, out_ptr, out_len);
            code
        }
        Err(_) => -2,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_symbols_json(out_ptr: *mut *mut u8, out_len: *mut usize) -> i32 {
    if out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    let res = catch_unwind(AssertUnwindSafe(symbols::catalog_json));
    match res {
        Ok(json) => {
            alloc_bytes(json.into_bytes(), out_ptr, out_len);
            0
        }
        Err(_) => -2,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn typst_d_latex_to_typst(
    latex_ptr: *const u8,
    latex_len: usize,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    if out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    let bytes = if latex_ptr.is_null() || latex_len == 0 {
        &[][..]
    } else {
        unsafe { slice::from_raw_parts(latex_ptr, latex_len) }
    };
    let Ok(s) = std::str::from_utf8(bytes) else {
        return -3;
    };
    let res = catch_unwind(AssertUnwindSafe(|| latex::latex_to_typst(s)));
    match res {
        Ok(out) => {
            alloc_bytes(out.into_bytes(), out_ptr, out_len);
            0
        }
        Err(_) => -2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn compile_render_svg_pdf_hit_test_patch() {
        let mut sess = TypstSession::new(None, None);
        sess.set_source(
            "main.typ",
            "= Hello World\n\nThis is a test paragraph.\n\n$ E = m c^2 $\n".to_string(),
        );
        let rep = sess.compile("main.typ").expect("compile");
        assert!(rep.ok, "diagnostics: {:?}", rep.diagnostics);
        assert_eq!(rep.page_count, 1);
        assert_eq!(rep.outline.len(), 1);
        assert_eq!(rep.outline[0].title, "Hello World");

        let (w, h, rgba) = sess.render_page_rgba(0, 72.0).expect("render rgba");
        assert!(w > 100 && h > 100);
        assert_eq!(rgba.len(), (w * h * 4) as usize);

        let svg = sess.render_page_svg(0).expect("render svg");
        assert!(svg.contains("<svg"));

        let pdf = sess.export_pdf().expect("export pdf");
        assert!(pdf.starts_with(b"%PDF-"));

        // Invalid syntax patch must roll back cleanly.
        let bad = sess.patch_span("main.typ", 0, 13, "#let broken( = ", true);
        assert!(!bad.ok);
        assert!(bad.rolled_back);

        // Valid patch updates source.
        let good = sess.patch_span("main.typ", 2, 13, "Updated Title", true);
        assert!(good.ok, "err: {}", good.error);
        assert!(good.new_source.contains("Updated Title"));

        let syms = symbols::build_catalog();
        assert!(syms.len() > 200, "expected rich codex symbol catalog, got {}", syms.len());
    }

    #[test]
    fn vfs_callback_compiles_multifile_doc() {
        unsafe extern "C" fn mock_vfs_read(
            _user: *mut c_void,
            rel_path: *const c_char,
            out_ptr: *mut *mut u8,
            out_len: *mut usize,
        ) -> i32 {
            let rel = c_str_to_string(rel_path).unwrap_or_default();
            if rel == "chapter.typ" {
                let data = b"== Included Chapter\nFrom virtual filesystem!".to_vec();
                alloc_bytes(data, out_ptr, out_len);
                return 0;
            }
            1
        }
        unsafe extern "C" fn mock_vfs_free(_user: *mut c_void, ptr: *mut u8, len: usize) {
            unsafe { typst_d_free_bytes(ptr, len) };
        }

        let hook = VfsHook {
            read_cb: Some(mock_vfs_read),
            free_cb: Some(mock_vfs_free),
            user_data: 0,
        };
        let mut sess = TypstSession::new(None, Some(hook));
        sess.set_source("main.typ", "= Book\n#include \"chapter.typ\"\n".to_string());
        let rep = sess.compile("main.typ").expect("compile");
        assert!(rep.ok, "vfs compile failed: {:?}", rep.diagnostics);
        assert_eq!(rep.page_count, 1);
        let _ = CString::new("ok").unwrap();
    }
}
