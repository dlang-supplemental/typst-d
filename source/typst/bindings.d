/// Raw C ABI declarations matching `typst_bridge/src/lib.rs`.
module typst.bindings;

import core.stdc.stdint : uint8_t, uint32_t;

extern (C) nothrow
{
    alias TypstSessionHandle = void*;

    /// Optional VFS callback invoked by Typst's `World::file` for project-relative paths.
    /// Return 0 on success (with `*outPtr`/`*outLen` populated), non-zero to fall through.
    alias TypstVfsReadFn = int function(
        void* userData,
        const(char)* relPath,
        uint8_t** outPtr,
        size_t* outLen,
    );

    alias TypstVfsFreeFn = void function(
        void* userData,
        uint8_t* ptr,
        size_t len,
    );
}

extern (C) nothrow @nogc
{

    const(char)* typst_d_version();
    void typst_d_free_bytes(uint8_t* ptr, size_t len);

    TypstSessionHandle typst_d_session_new(
        const(char)* rootDir,
        TypstVfsReadFn vfsReadCb,
        TypstVfsFreeFn vfsFreeCb,
        void* vfsUserData,
    );
    void typst_d_session_free(TypstSessionHandle session);

    int typst_d_session_set_root(TypstSessionHandle session, const(char)* rootDir);
    int typst_d_session_set_source(
        TypstSessionHandle session,
        const(char)* relPath,
        const(uint8_t)* utf8Ptr,
        size_t utf8Len,
    );
    void typst_d_session_clear_overlays(TypstSessionHandle session);

    int typst_d_compile(
        TypstSessionHandle session,
        const(char)* mainRelPath,
        uint8_t** outPtr,
        size_t* outLen,
    );

    int typst_d_render_page_rgba(
        TypstSessionHandle session,
        size_t pageIndex,
        float ppi,
        uint32_t* outW,
        uint32_t* outH,
        uint8_t** outPtr,
        size_t* outLen,
    );

    int typst_d_render_page_svg(
        TypstSessionHandle session,
        size_t pageIndex,
        uint8_t** outPtr,
        size_t* outLen,
    );

    int typst_d_export_pdf(
        TypstSessionHandle session,
        uint8_t** outPtr,
        size_t* outLen,
    );

    int typst_d_hit_test(
        TypstSessionHandle session,
        size_t pageIndex,
        double xPt,
        double yPt,
        uint8_t** outPtr,
        size_t* outLen,
    );

    int typst_d_jump_from_cursor(
        TypstSessionHandle session,
        const(char)* relPath,
        size_t byteOffset,
        uint8_t** outPtr,
        size_t* outLen,
    );

    int typst_d_patch_span(
        TypstSessionHandle session,
        const(char)* relPath,
        size_t spanStart,
        size_t spanEnd,
        const(uint8_t)* replacementPtr,
        size_t replacementLen,
        int verifyCompile,
        uint8_t** outPtr,
        size_t* outLen,
    );

    int typst_d_symbols_json(uint8_t** outPtr, size_t* outLen);

    int typst_d_latex_to_typst(
        const(uint8_t)* latexPtr,
        size_t latexLen,
        uint8_t** outPtr,
        size_t* outLen,
    );
}
