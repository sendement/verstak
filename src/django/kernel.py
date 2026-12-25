"""A notebook's Python: one process for all its cells, with the project's models at hand.

Questions come on stdin, a line of JSON each; what the cells give goes out as lines
of JSON too, the outputs in the form a .ipynb file keeps them."""

import ast
import base64
import builtins
import io
import json
import linecache
import os
import re
import secrets
import signal
import subprocess
import sys
import threading
import time
import traceback
import types
import warnings

ROWS = 200
MOST = 1_000_000  # characters printed by a cell

asked = os.fdopen(os.dup(0), "rb")
told = os.fdopen(os.dup(1), "wb")
trouble = os.fdopen(os.dup(2), "w")
os.dup2(os.open(os.devnull, os.O_RDONLY), 0)

lock = threading.RLock()
now = {"id": 0, "said": 0}
# What Ctrl+C may break off: a cell, but not a line being told.
state = {"runs": False, "tells": 0, "stop": False}
main_thread = threading.main_thread()


def stop(*_):
    if state["runs"]:
        if state["tells"]:
            state["stop"] = True
        else:
            raise KeyboardInterrupt


signal.signal(signal.SIGINT, stop)


def tell(ev, **more):
    mine = threading.current_thread() is main_thread
    if mine:
        state["tells"] += 1
    try:
        line = json.dumps({"ev": ev, **more}, ensure_ascii=False, default=str).encode("utf-8", "replace") + b"\n"
        with lock:
            told.write(line)
            told.flush()
    finally:
        if mine:
            state["tells"] -= 1
    if mine and state["stop"] and not state["tells"]:
        state["stop"] = False
        if state["runs"]:
            raise KeyboardInterrupt


def give(out):
    flush()
    tell("out", id=now["id"], out=out)


def say(name, text):
    """Printed text, up to a point."""
    if not text or now["said"] > MOST:
        return
    now["said"] += len(text)
    if now["said"] > MOST:
        text = text[: MOST // 10] + "\n… (дальше не показано / the rest isn't shown)\n"
    tell("out", id=now["id"], out={"output_type": "stream", "name": name, "text": text})


class Printed(io.TextIOBase):
    """sys.stdout: gathers small bits, told by lines or after a moment."""

    encoding = "utf-8"
    errors = "replace"

    def __init__(self, name, fd):
        self.name, self.fd, self.bits, self.size, self.since = name, fd, [], 0, 0
        self.buffer = io.FileIO(fd, "wb", closefd=False)
        # (Held till it's told, so that nothing overtakes it.)
        self.hold = threading.RLock()

    def writable(self):
        return True

    def fileno(self):
        return self.fd

    def write(self, s):
        if not isinstance(s, str):
            raise TypeError(f"write() argument must be str, not {type(s).__name__}")
        with self.hold:
            if not self.bits:
                self.since = time.monotonic()
            self.bits.append(s)
            self.size += len(s)
            due = self.size > 8000 or time.monotonic() - self.since > 0.1
        if due:
            self.flush()
        return len(s)

    def flush(self):
        with self.hold:
            text, self.bits, self.size = "".join(self.bits), [], 0
            say(self.name, text)


sys.stdout, sys.stderr = Printed("stdout", 1), Printed("stderr", 2)
prints = (sys.stdout, sys.stderr)


def flush():
    for p in prints:
        p.flush()


def ticks():
    while True:
        time.sleep(0.15)
        for p in prints:
            if p.bits:
                p.flush()


# What programs started from a cell print (and C code) comes by pipes.
mark = secrets.token_hex(12).encode()
reached = {1: threading.Event(), 2: threading.Event()}


def listen(fd, name, pipe):
    import codecs

    text = codecs.getincrementaldecoder("utf-8")("replace")
    kept = b""
    while True:
        try:
            got = os.read(pipe, 65536)
        except OSError:
            return
        if not got:
            return
        kept += got
        while mark in kept:
            before, kept = kept.split(mark, 1)
            say(name, text.decode(before))
            reached[fd].set()
        # (The mark may have come in part.)
        keep = next((n for n in range(min(len(mark) - 1, len(kept)), 0, -1) if kept.endswith(mark[:n])), 0)
        say(name, text.decode(kept[: len(kept) - keep]))
        kept = kept[len(kept) - keep :]


for fd, name in ((1, "stdout"), (2, "stderr")):
    r, w = os.pipe()
    os.dup2(w, fd)
    os.close(w)
    threading.Thread(target=listen, args=(fd, name, r), daemon=True).start()
threading.Thread(target=ticks, daemon=True).start()


def settled():
    """All that was printed has been told."""
    flush()
    for fd, e in reached.items():
        e.clear()
        try:
            os.write(fd, mark)
        except OSError:
            continue
        e.wait(1)


# ---- what a cell gives


orm = {"__name__": "orm"}


def program(event, _):
    # (What's printed before a program starts comes before its words.)
    if event in ("subprocess.Popen", "os.system"):
        flush()


sys.addaudithook(program)


def text_of(v):
    import pprint

    try:
        s = pprint.pformat(v, width=110, compact=True) if isinstance(v, (dict, list, tuple, set, frozenset)) else repr(v)
    except Exception as e:
        s = f"<{type(v).__name__}: {type(e).__name__}: {e}>"
    return s if len(s) < 100_000 else s[:100_000] + "…"


def frame(v):
    """A pandas or polars table as rows."""
    from itertools import islice

    kind = type(v).__name__
    if kind == "Series" and hasattr(v, "to_frame"):
        v = v.to_frame()
    if type(v).__name__ != "DataFrame" or type(v).__module__.split(".")[0] not in ("pandas", "polars"):
        return None
    total = len(v)
    if hasattr(v, "itertuples"):
        cols = [" / ".join(map(str, k)) if isinstance(k, tuple) else str(k) for k in v.columns]
        rows = [["" if x is None else str(x) for x in r] for r in islice(v.itertuples(name=None), ROWS)]
        cols = ["", *cols]
    else:
        cols, rows = list(v.columns), [[None if x is None else str(x) for x in r] for r in v.head(ROWS).iter_rows()]
    return {"columns": cols, "rows": rows, "total": total, "more": total > ROWS}


def rows_of(v):
    got = frame(v)
    if got or "table" not in orm:
        return got
    # (A plain list of numbers reads better as it is.)
    if isinstance(v, dict) or isinstance(v, (list, tuple, set)) and not (v and all(isinstance(x, dict) or hasattr(x, "_meta") for x in v)):
        return None
    if isinstance(v, tuple) and hasattr(v, "_fields"):
        return None
    t = orm["table"](v, 0, ROWS)
    if t is None:
        return None
    if len(t["rows"]) == 1 and hasattr(v, "_meta"):
        # One object: its fields one under another.
        return {"columns": [type(v).__name__, str(v)[:80]], "rows": [[c["name"], x] for c, x in zip(t["columns"], t["rows"][0])], "total": None, "more": False}
    total = t["total"]
    if total is None and not t["more"]:
        total = len(t["rows"])
    return {"columns": [c["name"] for c in t["columns"]], "rows": t["rows"], "total": total, "more": t["more"]}


def html_of(t):
    from html import escape

    cell = lambda x: "<td>" + ("<i>NULL</i>" if x is None else escape(x)) + "</td>"
    head = "".join(f"<th>{escape(c)}</th>" for c in t["columns"])
    return f"<table><thead><tr>{head}</tr></thead><tbody>" + "".join("<tr>" + "".join(map(cell, r)) + "</tr>" for r in t["rows"]) + "</tbody></table>"


def data_of(v):
    """A value as .ipynb files have it: by kinds of content."""
    t = rows_of(v)
    if t:
        n = t["total"] if t["total"] is not None else f"{len(t['rows'])}+"
        return {"text/plain": f"<{type(v).__name__}: {n}>", "text/html": html_of(t), "application/vnd.verstak.table+json": t}
    data = {"text/plain": text_of(v)}
    if type(v).__name__ == "Figure" and hasattr(v, "savefig"):
        data["image/png"] = png(v)
        sys.modules["matplotlib.pyplot"].close(v)
        return data
    if isinstance(v, type):
        return data
    for kind, how in (("image/png", "_repr_png_"), ("text/html", "_repr_html_"), ("text/markdown", "_repr_markdown_")):
        try:
            got = getattr(v, how)()
        except Exception:
            continue
        if got:
            data[kind] = base64.b64encode(got).decode() if isinstance(got, bytes) else str(got)
    return data


def png(fig):
    b = io.BytesIO()
    fig.savefig(b, format="png", dpi=110, bbox_inches="tight")
    return base64.b64encode(b.getvalue()).decode()


def display(*all):
    for v in all:
        give({"output_type": "display_data", "metadata": {}, "data": data_of(v)})


def figures():
    plt = sys.modules.get("matplotlib.pyplot")
    for n in plt.get_fignums() if plt and hasattr(plt, "get_fignums") else []:
        fig = plt.figure(n)
        give({"output_type": "display_data", "metadata": {}, "data": {"text/plain": repr(fig), "image/png": png(fig)}})
        plt.close(fig)


# ---- the database


def watch():
    """The queries of the cell, counted from here."""
    if "names" not in orm:
        return
    from django.db import close_old_connections, connections

    close_old_connections()
    for c in connections.all():
        c.force_debug_cursor = True
        c.queries_log.clear()


def queries():
    if "names" not in orm:
        return
    from django.db import connections

    all = [q for c in connections.all() for q in c.queries_log if "sql" in q]
    if all:
        tell("sql", id=now["id"], total=len(all), list=[{"sql": q["sql"][:5000], "ms": round(float(q.get("time") or 0) * 1000, 1)} for q in all[:100]])


# ---- running


def shell(line):
    done = subprocess.run(line, shell=True)
    settled()
    if done.returncode:
        print(f"[{done.returncode}]", file=sys.stderr)


def plain(code):
    """Jupyter's lines that aren't Python: !command, %matplotlib."""
    out = []
    for l in code.split("\n"):
        bare = l.lstrip()
        lead = l[: len(l) - len(bare)]
        if bare.startswith("!"):
            l = f"{lead}__shell__({bare[1:]!r})"
        elif bare.startswith("%"):
            word = bare.split()[0]
            if word not in ("%matplotlib", "%config", "%load_ext", "%autoreload"):
                raise SyntaxError(f"{word}: команды Jupyter здесь не работают / Jupyter's commands don't work here")
            l = f"{lead}pass"
        out.append(l)
    return "\n".join(out)


def run(code, name, space):
    try:
        tree = ast.parse(code, name)
    except SyntaxError:
        if not re.search(r"^\s*[!%]", code, re.M):
            raise
        code = plain(code)
        tree = ast.parse(code, name)
    lines = [l + "\n" for l in code.split("\n")]
    linecache.cache[name] = (len(code), None, lines, name)
    last = None
    if tree.body and isinstance(tree.body[-1], ast.Expr) and not code.rstrip().endswith(";"):
        last = ast.Expression(tree.body.pop().value)
    value = None
    for part, how in ((tree, "exec"), (last, "eval")):
        if part is None:
            continue
        c = compile(part, name, how, ast.PyCF_ALLOW_TOP_LEVEL_AWAIT, True)
        value = eval(c, space)
        if c.co_flags & 0x80:  # CO_COROUTINE: `await` outside a function
            value = wait_for(value)
    return value


loop = None


def wait_for(co):
    global loop
    import asyncio

    loop = loop or asyncio.new_event_loop()
    task = loop.create_task(co)
    try:
        return loop.run_until_complete(task)
    except KeyboardInterrupt:
        task.cancel()
        loop.run_until_complete(asyncio.gather(task, return_exceptions=True))
        raise


def trace(e):
    """What went wrong, without how the cell was run."""
    te = traceback.TracebackException(type(e), e, e.__traceback__)
    bare = isinstance(e, SyntaxError)
    seen, todo = set(), [te]
    while todo:
        x = todo.pop()
        if x is None or id(x) in seen:
            continue
        seen.add(id(x))
        x.stack = traceback.StackSummary.from_list([f for f in x.stack if f.filename != "kernel.py" and not (bare and f.filename == ast.__file__)])
        todo += [x.__cause__, x.__context__]
    lines = list(te.format(chain=not bare))
    if not te.stack and lines and lines[0].startswith("Traceback"):
        lines = lines[1:]
    return "".join(lines)


def no_input(prompt=""):
    raise RuntimeError("input(): в блокноте вопросов задать нельзя, запишите ответ в переменную / a notebook can't ask, put the answer into a variable")


def start(q):
    builtins.input = no_input
    os.environ.setdefault("MPLBACKEND", "agg")
    warnings.filterwarnings("ignore", message=".*non-interactive.*")
    global own
    own = sys.modules["__main__"]
    main = types.ModuleType("__main__")
    sys.modules["__main__"] = main
    space = main.__dict__
    sys.path.insert(0, os.getcwd())
    about = {"python": sys.version.split()[0]}
    if os.path.exists("manage.py"):
        try:
            exec(compile(q["orm"], "orm.py", "exec"), orm)
            orm["setup"]()
            import django

            space.update(orm["space"]())
            about.update(django=django.get_version(), models=sorted(orm["names"]().values()))
        except BaseException as e:
            orm.pop("table", None)
            orm.pop("names", None)
            about["error"] = trace(e)
    # (Not to be shadowed by a model of that name, nor shadow it.)
    space.setdefault("display", display)
    space["__shell__"] = shell
    settled()
    tell("ready", **about)
    return space


def cell(q, space):
    now.update(id=q["id"], said=0)
    tell("start", id=q["id"])
    began, ok = time.perf_counter(), True
    state["stop"] = False
    state["runs"] = True
    try:
        try:
            watch()
            value = run(q["code"], f"<{q['name']}>", space)
            if value is not None:
                space["_"] = value
                give({"output_type": "execute_result", "metadata": {}, "execution_count": q["count"], "data": data_of(value)})
            figures()
        finally:
            state["runs"] = False
    except BaseException as e:
        ok = False
        kind = type(e).__name__
        text = trace(e)
        give({"output_type": "error", "ename": kind, "evalue": str(e), "traceback": text.rstrip("\n").split("\n")})
    took = time.perf_counter() - began
    try:
        queries()
    except Exception:
        pass
    settled()
    tell("done", id=q["id"], ok=ok, took=took)


def lines():
    """What's asked. Windows has no Ctrl+C for a program without a console: there
    a thread reads along, and a stop is told by a line."""
    if os.name != "nt" and not os.environ.get("VERSTAK_STOP_BY_LINE"):
        yield from asked
        return
    import _thread
    import queue

    q = queue.SimpleQueue()

    def read():
        for line in asked:
            if line.strip() == b'"stop"':
                _thread.interrupt_main()
            else:
                q.put(line)
        os._exit(0)

    threading.Thread(target=read, daemon=True).start()
    while True:
        yield q.get()


space = {}
for line in lines():
    q = json.loads(line)
    if q["do"] == "start":
        space = start(q)
    else:
        cell(q, space)
os._exit(0)
