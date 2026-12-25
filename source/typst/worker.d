/// Crash-isolated JSON-RPC client wrapping the `typst-worker` child process.
/// Launches headlessly (`Config.suppressConsole`) with `--watch-pid <self>`
/// so it exits automatically if the parent editor crashes or closes.
module typst.worker;

import core.sync.mutex : Mutex;
import std.base64 : Base64;
import std.conv : to;
import std.file : exists, thisExePath;
import std.json;
import std.path : buildPath, dirName;
import std.process : Config, pipeProcess, ProcessPipes, Redirect, thisProcessID, tryWait, wait;
import std.string : strip;
import typst.types;

final class TypstWorkerClient
{
    private ProcessPipes _pipes;
    private bool _running;
    private ulong _nextId = 1;
    private string _workerExe;
    private Mutex _mu;
    private bool _autoRestart = true;
    private string _lastRootDir;
    private string[string] _lastOverlays;

    this(string workerExePath = "") @trusted
    {
        _mu = new Mutex();
        _workerExe = workerExePath.length ? workerExePath : findWorkerExe();
    }

    ~this() @trusted
    {
        shutdown();
    }

    static string findWorkerExe() @trusted
    {
        version (Windows)
            enum exeName = "typst-worker.exe";
        else
            enum exeName = "typst-worker";

        try
        {
            auto exeDir = dirName(thisExePath());
            foreach (cand; [
                buildPath(exeDir, exeName),
                buildPath(exeDir, "typst_bridge", "target", "release", exeName),
            ])
            {
                if (exists(cand))
                    return cand;
            }
        }
        catch (Exception) {}
        return exeName; // fall back to PATH
    }

    bool start() @trusted
    {
        synchronized (_mu)
        {
            return startLocked();
        }
    }

    private bool startLocked() @trusted
    {
        if (_running)
        {
            auto w = tryWait(_pipes.pid);
            if (!w.terminated)
                return true;
            _running = false;
        }
        try
        {
            auto pidStr = to!string(thisProcessID());
            _pipes = pipeProcess(
                [_workerExe, "--watch-pid", pidStr],
                Redirect.stdin | Redirect.stdout | Redirect.stderr,
                null,
                Config.suppressConsole,
            );
            _running = true;
            if (_lastRootDir.length)
                sendRawLocked("init", JSONValue(["rootDir": JSONValue(_lastRootDir)]));
            foreach (k, v; _lastOverlays)
                sendRawLocked("set_source", JSONValue(["relPath": JSONValue(k), "text": JSONValue(v)]));
            return true;
        }
        catch (Exception)
        {
            _running = false;
            return false;
        }
    }

    bool isRunning() @trusted
    {
        synchronized (_mu)
        {
            if (!_running) return false;
            return !tryWait(_pipes.pid).terminated;
        }
    }

    void shutdown() @trusted
    {
        synchronized (_mu)
        {
            if (!_running) return;
            try
            {
                sendRawLocked("shutdown", JSONValue(cast(string[string]) null));
                _pipes.stdin.close();
                wait(_pipes.pid);
            }
            catch (Exception) {}
            _running = false;
        }
    }

    private JSONValue sendRawLocked(string cmd, JSONValue params) @trusted
    {
        JSONValue req = JSONValue([
            "id": JSONValue(_nextId++),
            "cmd": JSONValue(cmd),
            "params": params,
        ]);
        _pipes.stdin.writeln(req.toString());
        _pipes.stdin.flush();
        auto line = _pipes.stdout.readln();
        if (line.length == 0)
            throw new Exception("typst-worker closed stdout unexpectedly");
        return parseJSON(line.strip);
    }

    private JSONValue request(string cmd, JSONValue params) @trusted
    {
        synchronized (_mu)
        {
            if (!_running && !startLocked())
                return JSONValue(["ok": JSONValue(false), "error": JSONValue("failed to launch typst-worker")]);
            try
            {
                return sendRawLocked(cmd, params);
            }
            catch (Exception e)
            {
                if (!_autoRestart)
                    return JSONValue(["ok": JSONValue(false), "error": JSONValue(e.msg)]);
                _running = false;
                if (!startLocked())
                    return JSONValue(["ok": JSONValue(false), "error": JSONValue("restart failed: " ~ e.msg)]);
                try
                {
                    return sendRawLocked(cmd, params);
                }
                catch (Exception e2)
                {
                    return JSONValue(["ok": JSONValue(false), "error": JSONValue(e2.msg)]);
                }
            }
        }
    }

    bool ping() @trusted
    {
        auto r = request("ping", JSONValue(cast(string[string]) null));
        return ("ok" in r) && r["ok"].boolean;
    }

    void initProject(string rootDir) @trusted
    {
        synchronized (_mu) _lastRootDir = rootDir;
        request("init", JSONValue(["rootDir": JSONValue(rootDir)]));
    }

    void setSource(string relPath, string text) @trusted
    {
        synchronized (_mu) _lastOverlays[relPath] = text;
        request("set_source", JSONValue(["relPath": JSONValue(relPath), "text": JSONValue(text)]));
    }

    void clearOverlays() @trusted
    {
        synchronized (_mu) _lastOverlays = null;
        request("clear_overlays", JSONValue(cast(string[string]) null));
    }

    CompileResult compile(string mainRelPath = "main.typ") @trusted
    {
        auto r = request("compile", JSONValue(["main": JSONValue(mainRelPath)]));
        if (("ok" in r) && r["ok"].boolean && ("result" in r))
            return parseCompileResult(r["result"].toString());
        CompileResult fail;
        string msg = ("error" in r) ? r["error"].str : "worker compile error";
        fail.diagnostics = [TypstDiagnostic("error", mainRelPath, 0, 0, 0, 0, msg)];
        return fail;
    }

    RgbaImage renderPageRgba(size_t pageIndex, float ppi = 96.0f) @trusted
    {
        RgbaImage img;
        auto r = request("render_page_rgba", JSONValue([
            "page": JSONValue(pageIndex),
            "ppi": JSONValue(cast(double) ppi),
        ]));
        if (!("ok" in r) || !r["ok"].boolean)
            return img;
        img.width = cast(uint) r["width"].integer;
        img.height = cast(uint) r["height"].integer;
        img.pixels = Base64.decode(r["rgbaBase64"].str);
        return img;
    }

    string renderPageSvg(size_t pageIndex) @trusted
    {
        auto r = request("render_page_svg", JSONValue(["page": JSONValue(pageIndex)]));
        return (("ok" in r) && r["ok"].boolean && ("svg" in r)) ? r["svg"].str : "";
    }

    bool exportPdfToFile(string outPath, out string errorMsg) @trusted
    {
        errorMsg = "";
        auto r = request("export_pdf", JSONValue(["outPath": JSONValue(outPath)]));
        if (("ok" in r) && r["ok"].boolean)
            return true;
        errorMsg = ("error" in r) ? r["error"].str : "export failed";
        return false;
    }

    HitTestResult hitTest(size_t pageIndex, double xPt, double yPt) @trusted
    {
        auto r = request("hit_test", JSONValue([
            "page": JSONValue(pageIndex),
            "xPt": JSONValue(xPt),
            "yPt": JSONValue(yPt),
        ]));
        if (("ok" in r) && r["ok"].boolean && ("result" in r))
            return parseHitTestResult(r["result"].toString());
        return HitTestResult.init;
    }

    JumpTarget jumpFromCursor(string relPath, size_t byteOffset) @trusted
    {
        auto r = request("jump_from_cursor", JSONValue([
            "relPath": JSONValue(relPath),
            "byteOffset": JSONValue(byteOffset),
        ]));
        if (("ok" in r) && r["ok"].boolean && ("result" in r))
            return parseJumpTarget(r["result"].toString());
        return JumpTarget.init;
    }

    PatchResult patchSpan(string relPath, size_t spanStart, size_t spanEnd, string replacement, bool verifyCompile = true) @trusted
    {
        auto r = request("patch_span", JSONValue([
            "relPath": JSONValue(relPath),
            "spanStart": JSONValue(spanStart),
            "spanEnd": JSONValue(spanEnd),
            "replacement": JSONValue(replacement),
            "verifyCompile": JSONValue(verifyCompile),
        ]));
        if (("ok" in r) && r["ok"].boolean && ("result" in r))
            return parsePatchResult(r["result"].toString());
        PatchResult fail;
        fail.error = ("error" in r) ? r["error"].str : "patch failed";
        return fail;
    }

    SymbolEntry[] symbols() @trusted
    {
        auto r = request("symbols", JSONValue(cast(string[string]) null));
        if (("ok" in r) && r["ok"].boolean && ("result" in r))
            return parseSymbolCatalog(r["result"].toString());
        return null;
    }

    string latexToTypst(string latex) @trusted
    {
        auto r = request("latex_to_typst", JSONValue(["latex": JSONValue(latex)]));
        return (("ok" in r) && r["ok"].boolean && ("result" in r)) ? r["result"].str : latex;
    }
}
