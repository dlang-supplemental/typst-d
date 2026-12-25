//! Spatial glyph-to-source-span index built from a compiled `PagedDocument`.
//! Enables direct on-page clicking ("Edit Typst like a PDF") with accurate editable classification.

use serde::Serialize;
use typst::layout::{Frame, FrameItem, Point, Transform};
use typst::syntax::{FileId, LinkedNode, Side, Span, SyntaxKind};
use typst::World;
use typst_layout::PagedDocument;

use crate::world::{BridgeWorld, line_col_at};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HitTestResult {
    pub matched: bool,
    pub file: String,
    pub span_start: usize,
    pub span_end: usize,
    pub line: usize,
    pub col: usize,
    pub kind: &'static str,
    pub editable: bool,
    pub text: String,
    pub bbox_pt: [f64; 4],
}

impl HitTestResult {
    pub fn miss() -> Self {
        Self {
            matched: false,
            file: String::new(),
            span_start: 0,
            span_end: 0,
            line: 0,
            col: 0,
            kind: "auto",
            editable: false,
            text: String::new(),
            bbox_pt: [0.0; 4],
        }
    }
}

struct GlyphBox {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    span: Span,
    text: String,
}

fn collect_frame(frame: &Frame, xf: Transform, out: &mut Vec<GlyphBox>) {
    for (pos, item) in frame.items() {
        let item_xf = xf.pre_concat(Transform::translate(pos.x, pos.y));
        match item {
            FrameItem::Group(group) => {
                let g_xf = item_xf.pre_concat(group.transform);
                collect_frame(&group.frame, g_xf, out);
            }
            FrameItem::Text(text) => {
                let size_pt = text.size.to_pt();
                let mut cursor_x = 0.0_f64;
                for glyph in &text.glyphs {
                    let adv = glyph.x_advance.at(text.size).to_pt();
                    let p0 = Point::new(
                        typst::layout::Abs::pt(cursor_x),
                        typst::layout::Abs::pt(-size_pt * 0.85),
                    )
                    .transform(item_xf);
                    let p1 = Point::new(
                        typst::layout::Abs::pt(cursor_x + adv.max(size_pt * 0.25)),
                        typst::layout::Abs::pt(size_pt * 0.25),
                    )
                    .transform(item_xf);
                    let span = glyph.span.0;
                    let text_slice = text
                        .text
                        .get(glyph.range())
                        .unwrap_or_default()
                        .to_string();
                    out.push(GlyphBox {
                        x0: p0.x.to_pt().min(p1.x.to_pt()),
                        y0: p0.y.to_pt().min(p1.y.to_pt()),
                        x1: p0.x.to_pt().max(p1.x.to_pt()),
                        y1: p0.y.to_pt().max(p1.y.to_pt()),
                        span,
                        text: text_slice,
                    });
                    cursor_x += adv;
                }
            }
            _ => {}
        }
    }
}

pub fn hit_test_page(
    world: &BridgeWorld,
    doc: &PagedDocument,
    page_index: usize,
    x_pt: f64,
    y_pt: f64,
) -> HitTestResult {
    let Some(page) = doc.pages().get(page_index) else {
        return HitTestResult::miss();
    };
    let mut boxes = Vec::new();
    collect_frame(&page.frame, Transform::identity(), &mut boxes);

    // First look for exact glyph containment, then nearest within small vertical/horizontal tolerance.
    let mut best_idx: Option<usize> = None;
    let mut best_dist = f64::MAX;
    for (i, b) in boxes.iter().enumerate() {
        let pad_y = 2.5;
        let pad_x = 1.5;
        if x_pt >= b.x0 - pad_x && x_pt <= b.x1 + pad_x && y_pt >= b.y0 - pad_y && y_pt <= b.y1 + pad_y {
            let cx = (b.x0 + b.x1) * 0.5;
            let cy = (b.y0 + b.y1) * 0.5;
            let d = (x_pt - cx).powi(2) + (y_pt - cy).powi(2);
            if d < best_dist {
                best_dist = d;
                best_idx = Some(i);
            }
        }
    }
    if best_idx.is_none() {
        for (i, b) in boxes.iter().enumerate() {
            let dx = if x_pt < b.x0 {
                b.x0 - x_pt
            } else if x_pt > b.x1 {
                x_pt - b.x1
            } else {
                0.0
            };
            let dy = if y_pt < b.y0 {
                b.y0 - y_pt
            } else if y_pt > b.y1 {
                y_pt - b.y1
            } else {
                0.0
            };
            let d = dx * dx + dy * dy;
            if d <= 144.0 && d < best_dist {
                best_dist = d;
                best_idx = Some(i);
            }
        }
    }

    // Fallback to typst_ide::jump_from_click if frame walk missed.
    if best_idx.is_none() {
        if let Some(page_num) = std::num::NonZeroUsize::new(page_index + 1) {
            let pos = typst::introspection::PagedPosition {
                page: page_num,
                point: Point::new(typst::layout::Abs::pt(x_pt), typst::layout::Abs::pt(y_pt)),
            };
            if let Some(typst_ide::Jump::File(id, offset)) = typst_ide::jump_from_click(world, doc, &pos) {
                return build_result_from_offset(world, id, offset, [x_pt - 8.0, y_pt - 6.0, x_pt + 8.0, y_pt + 6.0]);
            }
        }
        return HitTestResult::miss();
    }

    let g = &boxes[best_idx.unwrap()];
    if g.span.is_detached() {
        return HitTestResult {
            matched: true,
            file: String::new(),
            span_start: 0,
            span_end: 0,
            line: 0,
            col: 0,
            kind: "auto",
            editable: false,
            text: g.text.clone(),
            bbox_pt: [g.x0, g.y0, g.x1, g.y1],
        };
    }

    let Some(id) = g.span.id() else {
        return HitTestResult::miss();
    };
    let Some(range) = typst::WorldExt::range(world, g.span) else {
        return HitTestResult {
            matched: true,
            file: world.file_rel_path(id),
            span_start: 0,
            span_end: 0,
            line: 0,
            col: 0,
            kind: "locked",
            editable: false,
            text: g.text.clone(),
            bbox_pt: [g.x0, g.y0, g.x1, g.y1],
        };
    };

    // Merge bounding box across all glyphs sharing this span for crisp highlight overlay.
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (g.x0, g.y0, g.x1, g.y1);
    for b in &boxes {
        if b.span == g.span {
            min_x = min_x.min(b.x0);
            min_y = min_y.min(b.y0);
            max_x = max_x.max(b.x1);
            max_y = max_y.max(b.y1);
        }
    }

    build_result_from_span(world, id, range, [min_x, min_y, max_x, max_y])
}

fn build_result_from_offset(world: &BridgeWorld, id: FileId, offset: usize, bbox: [f64; 4]) -> HitTestResult {
    let Ok(src) = world.source(id) else {
        return HitTestResult::miss();
    };
    let clamped = offset.min(src.text().len());
    let range = LinkedNode::new(src.root())
        .leaf_at(clamped, Side::Before)
        .map(|n| n.range())
        .unwrap_or(clamped..clamped);
    build_result_from_span(world, id, range, bbox)
}

fn build_result_from_span(
    world: &BridgeWorld,
    id: FileId,
    mut range: std::ops::Range<usize>,
    bbox_pt: [f64; 4],
) -> HitTestResult {
    let Ok(src) = world.source(id) else {
        return HitTestResult::miss();
    };
    let full_text = src.text();
    let mut kind: &'static str = "text";
    let mut editable = true;

    if let Some(leaf) = LinkedNode::new(src.root()).leaf_at(range.start.min(full_text.len()), Side::After) {
        // Walk up to detect if inside an Equation or Str or Heading
        let mut cur = Some(leaf.clone());
        while let Some(node) = cur {
            match node.kind() {
                SyntaxKind::Equation => {
                    range = node.range();
                    kind = "math";
                    editable = true;
                    break;
                }
                SyntaxKind::Str => {
                    let r = node.range();
                    if r.len() >= 2 {
                        range = (r.start + 1)..(r.end - 1);
                    } else {
                        range = r;
                    }
                    kind = "string";
                    editable = true;
                    break;
                }
                SyntaxKind::Ref | SyntaxKind::Label => {
                    range = node.range();
                    kind = "atom";
                    editable = false;
                    break;
                }
                _ => cur = node.parent().cloned(),
            }
        }
    }

    let safe_start = range.start.min(full_text.len());
    let safe_end = range.end.min(full_text.len()).max(safe_start);
    let snippet = full_text.get(safe_start..safe_end).unwrap_or_default().to_string();
    let (line, col) = line_col_at(full_text, safe_start);

    HitTestResult {
        matched: true,
        file: world.file_rel_path(id),
        span_start: safe_start,
        span_end: safe_end,
        line,
        col,
        kind,
        editable,
        text: snippet,
        bbox_pt,
    }
}
