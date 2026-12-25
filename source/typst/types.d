/// Typed D value structs for Typst compilation, rendering, hit-testing, symbols, and patching.
module typst.types;

import std.json;

struct PageMetrics
{
    double widthPt = 595.28;
    double heightPt = 841.89;
}

struct TypstDiagnostic
{
    string severity; /// "error" | "warning"
    string file;
    size_t line;
    size_t col;
    size_t spanStart;
    size_t spanEnd;
    string message;
    string[] hints;
}

struct OutlineItem
{
    size_t level;
    string title;
    string file;
    size_t line;
    size_t spanStart;
    size_t spanEnd;
}

struct LabelItem
{
    string name;
    string file;
    size_t line;
}

struct CompileResult
{
    bool ok;
    size_t pageCount;
    ulong compileMs;
    PageMetrics[] pages;
    TypstDiagnostic[] diagnostics;
    OutlineItem[] outline;
    LabelItem[] labels;
}

struct RgbaImage
{
    uint width;
    uint height;
    ubyte[] pixels; /// Unpremultiplied RGBA8, length == width * height * 4
}

struct HitTestResult
{
    bool matched;
    string file;
    size_t spanStart;
    size_t spanEnd;
    size_t line;
    size_t col;
    string kind; /// "text" | "math" | "string" | "atom" | "locked" | "auto"
    bool editable;
    string text;
    double[4] bboxPt = [0, 0, 0, 0];
}

struct JumpTarget
{
    bool matched;
    size_t page;
    double xPt;
    double yPt;
}

struct PatchResult
{
    bool ok;
    bool rolledBack;
    string newSource;
    string error;
}

struct SymbolEntry
{
    string name;
    uint codepoint;
    string utf8;
    string category; /// "greek" | "arrows" | "operators" | "relations" | "logic" | "misc"
    string shorthand;
}

CompileResult parseCompileResult(string jsonText) @trusted
{
    CompileResult r;
    auto j = parseJSON(jsonText);
    if (j.type != JSONType.object)
        return r;
    if (auto p = "ok" in j) r.ok = p.boolean;
    if (auto p = "pageCount" in j) r.pageCount = cast(size_t) p.integer;
    if (auto p = "compileMs" in j) r.compileMs = cast(ulong) p.integer;
    if (auto p = "pages" in j) if (p.type == JSONType.array)
    {
        foreach (el; p.array)
        {
            PageMetrics pm;
            if (auto w = "widthPt" in el) pm.widthPt = w.type == JSONType.float_ ? w.floating : cast(double) w.integer;
            if (auto h = "heightPt" in el) pm.heightPt = h.type == JSONType.float_ ? h.floating : cast(double) h.integer;
            r.pages ~= pm;
        }
    }
    if (auto p = "diagnostics" in j) if (p.type == JSONType.array)
    {
        foreach (el; p.array)
        {
            TypstDiagnostic d;
            if (auto v = "severity" in el) d.severity = v.str;
            if (auto v = "file" in el) d.file = v.str;
            if (auto v = "line" in el) d.line = cast(size_t) v.integer;
            if (auto v = "col" in el) d.col = cast(size_t) v.integer;
            if (auto v = "spanStart" in el) d.spanStart = cast(size_t) v.integer;
            if (auto v = "spanEnd" in el) d.spanEnd = cast(size_t) v.integer;
            if (auto v = "message" in el) d.message = v.str;
            if (auto v = "hints" in el) if (v.type == JSONType.array)
            {
                foreach (h; v.array)
                    if (h.type == JSONType.string) d.hints ~= h.str;
            }
            r.diagnostics ~= d;
        }
    }
    if (auto p = "outline" in j) if (p.type == JSONType.array)
    {
        foreach (el; p.array)
        {
            OutlineItem it;
            if (auto v = "level" in el) it.level = cast(size_t) v.integer;
            if (auto v = "title" in el) it.title = v.str;
            if (auto v = "file" in el) it.file = v.str;
            if (auto v = "line" in el) it.line = cast(size_t) v.integer;
            if (auto v = "spanStart" in el) it.spanStart = cast(size_t) v.integer;
            if (auto v = "spanEnd" in el) it.spanEnd = cast(size_t) v.integer;
            r.outline ~= it;
        }
    }
    if (auto p = "labels" in j) if (p.type == JSONType.array)
    {
        foreach (el; p.array)
        {
            LabelItem l;
            if (auto v = "name" in el) l.name = v.str;
            if (auto v = "file" in el) l.file = v.str;
            if (auto v = "line" in el) l.line = cast(size_t) v.integer;
            r.labels ~= l;
        }
    }
    return r;
}

HitTestResult parseHitTestResult(string jsonText) @trusted
{
    HitTestResult h;
    auto j = parseJSON(jsonText);
    if (j.type != JSONType.object)
        return h;
    if (auto v = "matched" in j) h.matched = v.boolean;
    if (auto v = "file" in j) h.file = v.str;
    if (auto v = "spanStart" in j) h.spanStart = cast(size_t) v.integer;
    if (auto v = "spanEnd" in j) h.spanEnd = cast(size_t) v.integer;
    if (auto v = "line" in j) h.line = cast(size_t) v.integer;
    if (auto v = "col" in j) h.col = cast(size_t) v.integer;
    if (auto v = "kind" in j) h.kind = v.str;
    if (auto v = "editable" in j) h.editable = v.boolean;
    if (auto v = "text" in j) h.text = v.str;
    if (auto v = "bboxPt" in j) if (v.type == JSONType.array && v.array.length == 4)
    {
        foreach (i; 0 .. 4)
        {
            auto el = v.array[i];
            h.bboxPt[i] = el.type == JSONType.float_ ? el.floating : cast(double) el.integer;
        }
    }
    return h;
}

JumpTarget parseJumpTarget(string jsonText) @trusted
{
    JumpTarget t;
    auto j = parseJSON(jsonText);
    if (j.type != JSONType.object)
        return t;
    if (auto v = "matched" in j) t.matched = v.boolean;
    if (auto v = "page" in j) t.page = cast(size_t) v.integer;
    if (auto v = "xPt" in j) t.xPt = v.type == JSONType.float_ ? v.floating : cast(double) v.integer;
    if (auto v = "yPt" in j) t.yPt = v.type == JSONType.float_ ? v.floating : cast(double) v.integer;
    return t;
}

PatchResult parsePatchResult(string jsonText) @trusted
{
    PatchResult p;
    auto j = parseJSON(jsonText);
    if (j.type != JSONType.object)
        return p;
    if (auto v = "ok" in j) p.ok = v.boolean;
    if (auto v = "rolledBack" in j) p.rolledBack = v.boolean;
    if (auto v = "newSource" in j) p.newSource = v.str;
    if (auto v = "error" in j) p.error = v.str;
    return p;
}

SymbolEntry[] parseSymbolCatalog(string jsonText) @trusted
{
    SymbolEntry[] outItems;
    auto j = parseJSON(jsonText);
    if (j.type != JSONType.array)
        return outItems;
    foreach (el; j.array)
    {
        SymbolEntry s;
        if (auto v = "name" in el) s.name = v.str;
        if (auto v = "codepoint" in el) s.codepoint = cast(uint) v.integer;
        if (auto v = "utf8" in el) s.utf8 = v.str;
        if (auto v = "category" in el) s.category = v.str;
        if (auto v = "shorthand" in el) if (v.type == JSONType.string) s.shorthand = v.str;
        outItems ~= s;
    }
    return outItems;
}
