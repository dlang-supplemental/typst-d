/// Public entry point for `typst-d` — D bindings, C-ABI bridge, and
/// crash-isolated worker engine for Typst 0.15.
module typst;

public import typst.bindings;
public import typst.lexer;
public import typst.session;
public import typst.types;
public import typst.worker;

import std.string : strip;

enum string typstDVersion = strip(import("VERSION"));

unittest
{
    import std.algorithm : startsWith;
    import std.string : indexOf;

    auto ver = typstBridgeVersion();
    assert(ver.length > 0);
    assert(ver.indexOf("typst.0.15") >= 0);

    auto sess = new TypstSession();
    assert(sess.isValid);
    sess.setSource("main.typ", "= Hello Typst-D\n\nBody text with $x^2 + y^2 = z^2$.\n");
    auto rep = sess.compile("main.typ");
    assert(rep.ok);
    assert(rep.pageCount == 1);
    assert(rep.outline.length == 1);
    assert(rep.outline[0].title == "Hello Typst-D");

    auto rgba = sess.renderPageRgba(0, 72.0f);
    assert(rgba.width > 100 && rgba.height > 100);
    assert(rgba.pixels.length == rgba.width * rgba.height * 4);

    auto svg = sess.renderPageSvg(0);
    assert(svg.indexOf("<svg") >= 0);

    string pdfErr;
    auto pdf = sess.exportPdf(pdfErr);
    assert(pdfErr.length == 0);
    assert(pdf.length > 100);
    assert(cast(string) pdf[0 .. 5] == "%PDF-");

    // Syntax-safe patch rollback on invalid markup
    auto bad = sess.patchSpan("main.typ", 0, 15, "#let oops( =", true);
    assert(!bad.ok && bad.rolledBack);

    // Valid patch
    auto good = sess.patchSpan("main.typ", 2, 15, "Updated D", true);
    assert(good.ok);

    // VFS callback compiles multi-file doc without touching disk
    auto vfsSess = new TypstSession("", (string rel) @trusted {
        if (rel == "sub.typ")
            return cast(ubyte[]) "== Virtual Include\nHello from VFS!".dup;
        return null;
    });
    vfsSess.setSource("main.typ", "= Root\n#include \"sub.typ\"\n");
    auto vfsRep = vfsSess.compile("main.typ");
    assert(vfsRep.ok);
    assert(vfsRep.pageCount == 1);

    // Official codex symbol catalog
    auto syms = loadTypstSymbols();
    assert(syms.length > 200);

    // Built-in LaTeX-to-Typst conversion
    auto math = latexToTypst(r"$\frac{a}{b} + \alpha$");
    assert(math == "(a)/(b) + alpha", "got: " ~ math);
}
