# typst-d

D bindings, C-ABI bridge, and crash-isolated worker engine for [Typst](https://typst.app) `0.15.1`.

Public label: `0.1.0+typst.0.15`

## Features

- **In-process RAII session (`TypstSession`)** backed by a Rust staticlib (`typst_bridge`) embedding `typst`, `typst-syntax`, `typst-layout`, `typst-render`, `typst-svg`, `typst-pdf`, `typst-ide`, `typst-kit`, and `codex`.
- **Optional VFS callback (`VfsReadDelegate`)**: supply multi-file `#include` / `#image` / `.bib` bytes straight from memory or a virtual filesystem daemon such as `repodrive-vfsd` without touching disk.
- **Unpremultiplied RGBA8 page rasterization** ready for `dew`'s `DisplayList.imageBlit`, plus **SVG** rendering and native **PDF** export.
- **Direct on-page hit-testing (`hitTest`) & cursor jump (`jumpFromCursor`)** combining a `PagedDocument` glyph-to-span index with `typst-ide`.
- **Syntax-safe span patching (`patchSpan`)** with optional trial compilation and automatic rollback on syntax/compile errors.
- **Official `codex::SYM` math symbol catalog (`loadTypstSymbols`)** and built-in deterministic **LaTeX-to-Typst** math converter (`latexToTypst`).
- **Crash-isolated worker (`TypstWorkerClient` + `typst-worker`)**: spawns headlessly (`Config.suppressConsole`) with `--watch-pid <self>` so compiler panics or runaway loops never take down the host editor UI.
- **Fast `@nogc`-friendly Typst syntax tokenizer (`typst.lexer`)**.

## Install

```bash
dub add typst-d
```

Requires LDC (`ldc2`) and a Rust stable toolchain (`cargo`) for source builds (`preBuildCommands` builds `typst_bridge`). Prebuilt bridge libraries and `typst-worker` binaries are attached to GitHub Releases.

## Quick start

```d
import typst;

auto sess = new TypstSession();
sess.setSource("main.typ", "= Hello\n\n$ E = m c^2 $\n");
auto report = sess.compile("main.typ");
auto page0 = sess.renderPageRgba(0, 96.0f);
string err;
auto pdf = sess.exportPdf(err);
```

## License

MIT — see [LICENSE](LICENSE).
