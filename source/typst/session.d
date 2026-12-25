/// RAII in-process wrapper around the Typst 0.15 Rust C-ABI bridge.
/// Supports optional VFS read delegates so Typst compiles directly from
/// virtual filesystems like `repodrive-vfsd` without touching disk.
module typst.session;

import core.stdc.stdlib : free, malloc;
import core.stdc.string : memcpy;
import std.conv : to;
import std.string : fromStringz, toStringz;
import typst.bindings;
import typst.types;

alias VfsReadDelegate = ubyte[] delegate(string relPath) @trusted;

private struct VfsBridgeCtx
{
    VfsReadDelegate cb;
}

private extern (C) int vfsReadTrampoline(
    void* userData,
    const(char)* relPath,
    ubyte** outPtr,
    size_t* outLen,
) nothrow
{
    if (userData is null || relPath is null || outPtr is null || outLen is null)
        return 1;
    try
    {
        auto ctx = cast(VfsBridgeCtx*) userData;
        if (ctx.cb is null)
            return 1;
        auto rel = fromStringz(relPath).idup;
        auto data = ctx.cb(rel);
        if (data is null)
            return 1;
        if (data.length == 0)
        {
            *outPtr = cast(ubyte*) malloc(1);
            *outLen = 0;
            return 0;
        }
        auto buf = cast(ubyte*) malloc(data.length);
        if (buf is null)
            return 1;
        memcpy(buf, data.ptr, data.length);
        *outPtr = buf;
        *outLen = data.length;
        return 0;
    }
    catch (Throwable)
    {
        return 1;
    }
}

private extern (C) void vfsFreeTrampoline(void* userData, ubyte* ptr, size_t len) nothrow @nogc
{
    if (ptr !is null)
        free(ptr);
}

/// Returns the embedded bridge version string (e.g. `"0.1.0+typst.0.15.1"`).
string typstBridgeVersion() @trusted
{
    return fromStringz(typst_d_version()).idup;
}

/// Returns the full categorized official Typst symbol catalog (`codex::SYM`).
SymbolEntry[] loadTypstSymbols() @trusted
{
    ubyte* ptr;
    size_t len;
    if (typst_d_symbols_json(&ptr, &len) != 0 || ptr is null)
        return null;
    scope (exit) typst_d_free_bytes(ptr, len);
    auto txt = cast(string) ptr[0 .. len].idup;
    return parseSymbolCatalog(txt);
}

/// Converts LaTeX math (including `$..$`, `$$..$$`, `\(..\)`, `\[..\]`) into Typst math syntax.
string latexToTypst(string latex) @trusted
{
    ubyte* ptr;
    size_t len;
    if (typst_d_latex_to_typst(cast(const(ubyte)*) latex.ptr, latex.length, &ptr, &len) != 0 || ptr is null)
        return latex;
    scope (exit) typst_d_free_bytes(ptr, len);
    return cast(string) ptr[0 .. len].idup;
}

/// Stateful Typst compilation & rendering session.
final class TypstSession
{
    private TypstSessionHandle _handle;
    private VfsBridgeCtx* _vfsCtx;

    this(string rootDir = "", VfsReadDelegate vfsRead = null) @trusted
    {
        if (vfsRead !is null)
        {
            _vfsCtx = new VfsBridgeCtx(vfsRead);
            _handle = typst_d_session_new(
                rootDir.length ? toStringz(rootDir) : null,
                &vfsReadTrampoline,
                &vfsFreeTrampoline,
                _vfsCtx,
            );
        }
        else
        {
            _handle = typst_d_session_new(
                rootDir.length ? toStringz(rootDir) : null,
                null,
                null,
                null,
            );
        }
    }

    ~this() @trusted nothrow @nogc
    {
        if (_handle !is null)
        {
            typst_d_session_free(_handle);
            _handle = null;
        }
    }

    void close() @trusted nothrow @nogc
    {
        if (_handle !is null)
        {
            typst_d_session_free(_handle);
            _handle = null;
        }
    }

    bool isValid() const @safe @nogc pure nothrow
    {
        return _handle !is null;
    }

    void setRootDir(string rootDir) @trusted
    {
        if (_handle is null) return;
        typst_d_session_set_root(_handle, rootDir.length ? toStringz(rootDir) : null);
    }

    void setSource(string relPath, string utf8Content) @trusted
    {
        if (_handle is null) return;
        typst_d_session_set_source(
            _handle,
            toStringz(relPath),
            cast(const(ubyte)*) utf8Content.ptr,
            utf8Content.length,
        );
    }

    void clearOverlays() @trusted
    {
        if (_handle !is null)
            typst_d_session_clear_overlays(_handle);
    }

    CompileResult compile(string mainRelPath = "main.typ") @trusted
    {
        CompileResult empty;
        if (_handle is null) return empty;
        ubyte* ptr;
        size_t len;
        auto rc = typst_d_compile(_handle, toStringz(mainRelPath), &ptr, &len);
        if (ptr is null)
        {
            empty.diagnostics = [TypstDiagnostic("error", mainRelPath, 0, 0, 0, 0, "bridge compile error rc=" ~ to!string(rc))];
            return empty;
        }
        scope (exit) typst_d_free_bytes(ptr, len);
        return parseCompileResult(cast(string) ptr[0 .. len].idup);
    }

    RgbaImage renderPageRgba(size_t pageIndex, float ppi = 96.0f) @trusted
    {
        RgbaImage img;
        if (_handle is null) return img;
        uint w, h;
        ubyte* ptr;
        size_t len;
        if (typst_d_render_page_rgba(_handle, pageIndex, ppi, &w, &h, &ptr, &len) != 0 || ptr is null)
            return img;
        scope (exit) typst_d_free_bytes(ptr, len);
        img.width = w;
        img.height = h;
        img.pixels = ptr[0 .. len].dup;
        return img;
    }

    string renderPageSvg(size_t pageIndex) @trusted
    {
        if (_handle is null) return "";
        ubyte* ptr;
        size_t len;
        if (typst_d_render_page_svg(_handle, pageIndex, &ptr, &len) != 0 || ptr is null)
            return "";
        scope (exit) typst_d_free_bytes(ptr, len);
        return cast(string) ptr[0 .. len].idup;
    }

    ubyte[] exportPdf(out string errorMsg) @trusted
    {
        errorMsg = "";
        if (_handle is null)
        {
            errorMsg = "session closed";
            return null;
        }
        ubyte* ptr;
        size_t len;
        auto rc = typst_d_export_pdf(_handle, &ptr, &len);
        if (ptr is null)
        {
            errorMsg = "pdf export failed rc=" ~ to!string(rc);
            return null;
        }
        scope (exit) typst_d_free_bytes(ptr, len);
        if (rc != 0)
        {
            errorMsg = cast(string) ptr[0 .. len].idup;
            return null;
        }
        return ptr[0 .. len].dup;
    }

    HitTestResult hitTest(size_t pageIndex, double xPt, double yPt) @trusted
    {
        HitTestResult miss;
        if (_handle is null) return miss;
        ubyte* ptr;
        size_t len;
        if (typst_d_hit_test(_handle, pageIndex, xPt, yPt, &ptr, &len) != 0 || ptr is null)
            return miss;
        scope (exit) typst_d_free_bytes(ptr, len);
        return parseHitTestResult(cast(string) ptr[0 .. len].idup);
    }

    JumpTarget jumpFromCursor(string relPath, size_t byteOffset) @trusted
    {
        JumpTarget miss;
        if (_handle is null) return miss;
        ubyte* ptr;
        size_t len;
        if (typst_d_jump_from_cursor(_handle, toStringz(relPath), byteOffset, &ptr, &len) != 0 || ptr is null)
            return miss;
        scope (exit) typst_d_free_bytes(ptr, len);
        return parseJumpTarget(cast(string) ptr[0 .. len].idup);
    }

    PatchResult patchSpan(
        string relPath,
        size_t spanStart,
        size_t spanEnd,
        string replacement,
        bool verifyCompile = true,
    ) @trusted
    {
        PatchResult res;
        if (_handle is null)
        {
            res.error = "session closed";
            return res;
        }
        ubyte* ptr;
        size_t len;
        typst_d_patch_span(
            _handle,
            toStringz(relPath),
            spanStart,
            spanEnd,
            cast(const(ubyte)*) replacement.ptr,
            replacement.length,
            verifyCompile ? 1 : 0,
            &ptr,
            &len,
        );
        if (ptr is null)
        {
            res.error = "bridge patch error";
            return res;
        }
        scope (exit) typst_d_free_bytes(ptr, len);
        return parsePatchResult(cast(string) ptr[0 .. len].idup);
    }
}
