"""The project's models for the IDE: a question in JSON on stdin, the answer on stdout."""

import ast
import importlib
import json
import os
import re
import subprocess
import sys
import time
import traceback
from pathlib import Path

ROOT = Path.cwd()
CUT = 2000
# The IDE's own queries, not shown.
QUIET = [False]


class Wrong(Exception):
    """Said to the user as it is."""

    def __init__(self, text, **more):
        super().__init__(text)
        self.more = more


def setup():
    sys.path.insert(0, str(ROOT))
    found = re.search(r"DJANGO_SETTINGS_MODULE['\"],\s*['\"]([\w.]+)", (ROOT / "manage.py").read_text(encoding="utf-8"))
    os.environ.setdefault("DJANGO_SETTINGS_MODULE", found[1] if found else "config.settings")
    import django

    django.setup()


# ---- models


def own(path):
    try:
        parts = Path(path).resolve().relative_to(ROOT.resolve()).parts
    except (ValueError, TypeError):
        return False
    return not any(p in ("site-packages", "node_modules") or p.startswith(".") for p in parts)


def source_of(model):
    file = getattr(sys.modules.get(model.__module__), "__file__", None)
    return file if own(file) else None


def class_in(tree, name):
    for n in ast.walk(tree):
        if isinstance(n, ast.ClassDef) and n.name == name:
            return n
    raise Wrong(f"class {name}: not found")


def assigned(n):
    if isinstance(n, ast.Assign) and len(n.targets) == 1 and isinstance(n.targets[0], ast.Name):
        return n.targets[0].id
    if isinstance(n, ast.AnnAssign) and n.value and isinstance(n.target, ast.Name):
        return n.target.id


def written(text, name):
    """The fields as the class has them: {name: {...}}, and the class's line."""
    cls = class_in(ast.parse(text), name)
    out = {}
    for n in cls.body:
        field = assigned(n)
        if field and isinstance(n.value, ast.Call):
            get = lambda x: ast.get_source_segment(text, x) or ""
            out[field] = {
                "call": get(n.value.func),
                "args": [get(a) for a in n.value.args],
                "kwargs": [[k.arg, get(k.value)] for k in n.value.keywords if k.arg],
                "line": n.lineno,
            }
    return out, cls.lineno


def names():
    """What a model is called in a query: its class's name, app_Name when two have the same."""
    from django.apps import apps

    seen = {}
    for m in apps.get_models():
        seen.setdefault(m.__name__, []).append(m)
    out = {}
    for name, all in seen.items():
        mine = [m for m in all if source_of(m)]
        first = mine[0] if len(mine) == 1 else all[0] if len(all) == 1 else None
        for m in all:
            out[m] = name if m is first else f"{m._meta.app_label}_{name}"
    return out


def do_models(q):
    from django.apps import apps
    from django.conf import settings

    alias, texts, models, files = names(), {}, [], set()
    for m, name in alias.items():
        o, file = m._meta, source_of(m)
        code, line = {}, 0
        if file:
            files.add(file)
            try:
                if file not in texts:
                    texts[file] = Path(file).read_text(encoding="utf-8")
                code, line = written(texts[file], m.__name__)
            except (Wrong, SyntaxError, OSError):
                pass
        fields = []
        for f in [*o.concrete_fields, *o.many_to_many]:
            to = f.remote_field and f.related_model
            fields.append({
                "name": f.name,
                "type": f.get_internal_type(),
                "column": getattr(f, "column", None) or "",
                "null": bool(f.null),
                "unique": bool(f.unique),
                "pk": bool(f.primary_key),
                "many": bool(f.many_to_many),
                "to": to._meta.label if to and not isinstance(to, str) else None,
                "source": code.get(f.name),
            })
        back = []
        for r in o.related_objects:
            back.append({"name": r.name, "to": r.related_model._meta.label, "many": bool(r.multiple)})
        models.append({
            "label": o.label, "app": o.app_label, "name": m.__name__, "alias": name, "table": o.db_table, "title": str(o.verbose_name_plural),
            "file": file, "line": line, "managed": bool(o.managed), "fields": fields, "back": back,
        })
    mine = []
    for a in apps.get_app_configs():
        if own(a.path):
            mine.append(a.label)
            p = Path(a.path, "models.py")
            files.add(str(p if p.exists() else Path(a.path, "models")))
    models.sort(key=lambda m: (m["file"] is None, m["app"] not in mine))
    return {"models": models, "apps": mine, "files": sorted(files), "admin": admin_url(), "user": settings.AUTH_USER_MODEL}


def admin_url():
    try:
        from django.urls import reverse

        return reverse("admin:index")
    except Exception:
        return None


# ---- queries


def cell(v):
    from datetime import datetime

    from django.db.models import Model
    from django.utils import timezone

    if v is None:
        return None
    if isinstance(v, datetime) and timezone.is_aware(v):
        v = timezone.localtime(v)
    if isinstance(v, (bytes, memoryview)):
        return f"<{len(bytes(v))} B>"
    if isinstance(v, (dict, list)):
        try:
            v = json.dumps(v, ensure_ascii=False)
        except TypeError:
            pass
    if isinstance(v, Model):
        v = f"{v.pk} · {v}"
    s = str(v)
    return s if len(s) <= CUT else s[:CUT] + "…"


def can_edit(f):
    from django.db import models

    auto = getattr(f, "auto_now", False) or getattr(f, "auto_now_add", False)
    odd = (models.FileField, models.BinaryField, getattr(models, "GeneratedField", models.BinaryField))
    # (A password typed here would be kept as it is, not as a hash.)
    return f.editable and not (f.primary_key or auto or f.name == "password" or isinstance(f, odd))


def model_rows(model, rows, extra):
    from django.db.models import Model

    off = rows[0].get_deferred_fields() if rows else set()
    fields = [f for f in model._meta.concrete_fields if f.attname not in off]
    cols = [{"name": f.name, "type": f.get_internal_type(), "edit": can_edit(f), "to": f.related_model._meta.label if f.remote_field else None} for f in fields]
    cols += [{"name": n, "type": "", "edit": False, "to": None} for n in extra]
    data = [[cell(getattr(r, f.attname)) for f in fields] + [cell(getattr(r, n, None)) for n in extra] for r in rows]
    # (What a key points at: asked at once for all the rows, not in the SQL shown.)
    for i, f in enumerate(fields):
        if f.remote_field and isinstance(f.related_model, type) and issubclass(f.related_model, Model):
            keys = {getattr(r, f.attname) for r in rows} - {None}
            QUIET[0] = True
            try:
                to = f.target_field.attname
                there = {getattr(o, to): o for o in f.related_model._base_manager.using(rows[0]._state.db).filter(**{f"{to}__in": keys})} if keys else {}
                for row, r in zip(data, rows):
                    if getattr(r, f.attname) in there:
                        row[i] = f"{row[i]} · {str(there[getattr(r, f.attname)])[:80]}"
            except Exception:
                pass
            finally:
                QUIET[0] = False
    return {"columns": cols, "rows": data, "keys": [cell(r.pk) for r in rows], "model": model._meta.label}


def table(v, offset, limit):
    """Anything a query gives, as rows; None when it isn't rows."""
    from django.db.models import Model
    from django.db.models.query import QuerySet, RawQuerySet

    more, total = False, None
    if hasattr(v, "get_queryset") and hasattr(v, "model"):
        v = v.all()
    if isinstance(v, QuerySet):
        qs = v
        if qs.query.is_sliced or qs._result_cache is not None or qs.query.combinator:
            rows = list(qs)
            total = len(rows)
            rows = rows[offset : offset + limit + 1]
        else:
            rows = list(qs[offset : offset + limit + 1])
        more, rows = len(rows) > limit, rows[:limit]
        if not rows or isinstance(rows[0], Model):
            if issubclass(qs._iterable_class, __import__("django.db.models.query", fromlist=["x"]).ModelIterable):
                out = model_rows(qs.model, rows, list(qs.query.annotation_select))
                return {**out, "more": more, "total": total, "count": qs if total is None else None}
        names = None
    elif isinstance(v, RawQuerySet):
        rows, qs = list(v[: offset + limit + 1])[offset:], None
        more, rows = len(rows) > limit, rows[:limit]
        return {**model_rows(v.model, rows, list(v.annotations if hasattr(v, "annotations") else [])), "more": more, "total": None}
    elif isinstance(v, Model):
        return {**model_rows(type(v), [v], []), "more": False, "total": 1}
    elif isinstance(v, dict):
        rows, qs = [v], None
    elif isinstance(v, (list, tuple, set)) and v:
        rows, qs = list(v), None
        total = len(rows)
        more, rows = total > offset + limit, rows[offset : offset + limit]
        if rows and all(isinstance(r, Model) and type(r) is type(rows[0]) for r in rows):
            return {**model_rows(type(rows[0]), rows, []), "more": more, "total": total}
    else:
        return None
    if rows and all(isinstance(r, dict) for r in rows):
        names = list(dict.fromkeys(k for r in rows for k in r))
        data = [[cell(r.get(k)) for k in names] for r in rows]
    elif rows and all(isinstance(r, tuple) for r in rows):
        wide = max(map(len, rows))
        names = list(getattr(rows[0], "_fields", None) or (qs is not None and qs.query.values_select and [*qs.query.values_select, *qs.query.annotation_select]) or [])
        names = names if len(names) == wide else [str(i) for i in range(wide)]
        data = [[cell(x) for x in r] + [None] * (wide - len(r)) for r in rows]
    else:
        names, data = ["value"], [[cell(r)] for r in rows]
    return {"columns": [{"name": str(n), "type": "", "edit": False, "to": None} for n in names], "rows": data, "keys": [], "model": None, "more": more, "total": total, "count": qs if total is None else None}


def space():
    import datetime

    from django.conf import settings
    from django.contrib.contenttypes import models as _  # noqa: F401
    from django.db import connection, models, transaction
    from django.db.models import functions
    from django.utils import timezone

    s = {n: getattr(functions, n) for n in functions.__all__}
    s.update({n: getattr(models, n) for n in models.__all__ if n[0].isupper()})
    s.update(models=models, timezone=timezone, datetime=datetime.datetime, date=datetime.date, timedelta=datetime.timedelta, settings=settings, connection=connection, transaction=transaction)
    s.update({name: m for m, name in names().items()})
    return s


WRITE = re.compile(r"\s*(?:with\b.*?\b(?:insert|update|delete)\b|(?!select|explain|savepoint|release|rollback|begin|commit|set|show|pragma|values|with)\w+)", re.I | re.S)


def do_query(q):
    from django.db import connections, transaction

    try:
        tree = ast.parse(q["code"], "<query>")
    except SyntaxError as e:
        raise Wrong(f"{e.msg}: {(e.text or '').strip()}", line=e.lineno)
    last = ast.Expression(tree.body.pop().value) if tree.body and isinstance(tree.body[-1], ast.Expr) else None
    try:
        env = space()
    except Exception:
        # (A project without contenttypes.)
        env = {name: m for m, name in names().items()}
    log, changed = [], [0, 0]

    def watch(execute, sql, params, many, context):
        a = time.perf_counter()
        r = execute(sql, params, many, context)
        if QUIET[0]:
            return r
        ms = (time.perf_counter() - a) * 1000
        writes = bool(WRITE.match(sql))
        cur, conn = context["cursor"], context["connection"]
        if writes:
            changed[0] += 1
            changed[1] += max(cur.rowcount, 0)
        elif re.match(r"\s*(savepoint|release|rollback|begin|commit)\b", sql, re.I):
            return r
        if len(log) < 200:
            try:
                shown = conn.ops.last_executed_query(cur, sql, params) if not many else sql
            except Exception:
                shown = sql
            log.append({"sql": pretty(str(shown)), "shape": sql, "ms": round(ms, 2), "write": writes})
        return r

    outs, blocks = {}, []
    try:
        for c in connections.all():
            try:
                c.ensure_connection()
            except Exception:
                if c.alias == "default":
                    raise
                continue
            a = transaction.atomic(using=c.alias)
            a.__enter__()
            blocks.append((c, a))
        watched = [c.execute_wrapper(watch) for c, _ in blocks]
        for w in watched:
            w.__enter__()
        value = None
        count = None
        try:
            exec(compile(tree, "<query>", "exec"), env)
            if last:
                value = eval(compile(ast.fix_missing_locations(last), "<query>", "eval"), env)
            if q.get("explain"):
                if not hasattr(value, "explain"):
                    raise Wrong("EXPLAIN: only for a QuerySet")
                value = value.explain()
            outs = table(value, q.get("offset", 0), q.get("limit", 200)) or {"text": None if value is None else (value if isinstance(value, str) else repr(value))}
            count = outs.pop("count", None)
        finally:
            for w in watched:
                w.__exit__(None, None, None)
        if count is not None:
            if outs["rows"] and outs["more"] or q.get("offset"):
                outs["total"] = count.count()
            else:
                outs["total"] = len(outs["rows"])
    except Wrong:
        leave(blocks, False)
        raise
    except Exception as e:
        leave(blocks, False)
        line = next((f.lineno for f in reversed(traceback.extract_tb(e.__traceback__)) if f.filename == "<query>"), None)
        for x in log:
            x.pop("shape")
        raise Wrong(f"{type(e).__name__}: {e}", line=line, sql=log, trace=traceback.format_exc())
    keep = bool(q.get("write"))
    leave(blocks, keep)
    same = {}
    for x in log:
        shape = x.pop("shape")
        same[shape] = same.get(shape, 0) + 1
    return {**outs, "sql": log, "writes": changed[0], "changed": changed[1], "kept": keep, "repeats": max(same.values(), default=0)}


def leave(blocks, keep):
    from django.db import transaction

    for c, a in reversed(blocks):
        if not keep:
            transaction.set_rollback(True, using=c.alias)
        a.__exit__(None, None, None)


def pretty(sql):
    try:
        import sqlparse

        return sqlparse.format(sql, reindent=True, keyword_case="upper") if len(sql) < 20000 else sql
    except Exception:
        return sql


def do_set(q):
    """One value of one row."""
    from django.apps import apps
    from django.core.exceptions import ValidationError
    from django.db import DatabaseError, models

    m = apps.get_model(q["model"])
    try:
        f = m._meta.get_field(q["field"])
        o = m._base_manager.get(pk=q["key"])
        v = q["value"]
        if v is not None and isinstance(f, models.JSONField):
            v = json.loads(v)
        if v is None and not f.null:
            raise Wrong(f"{f.name}: null=False")
        setattr(o, f.attname, None if v is None else f.clean(v, o))
        if f.unique:
            o.validate_unique(exclude=[x.name for x in m._meta.fields if x is not f])
        also = [x.name for x in m._meta.concrete_fields if getattr(x, "auto_now", False)]
        o.save(update_fields=[f.name, *also])
    except ValidationError as e:
        raise Wrong(" ".join(e.messages))
    except m.DoesNotExist:
        raise Wrong("The row isn't there any more")
    except (DatabaseError, ValueError, TypeError) as e:
        raise Wrong(f"{type(e).__name__}: {e}")
    return {}


# ---- the source


def read(path):
    with open(path, encoding="utf-8", newline="") as f:
        return f.read()


def save(path, text):
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(text)


class Source:
    """A file changed by its syntax tree: the rest of it stays letter for letter."""

    def __init__(self, path):
        self.path = Path(path)
        text = read(path) if self.path.exists() else ""
        self.crlf = "\r\n" in text
        self.text = text.replace("\r\n", "\n")

    @property
    def tree(self):
        return ast.parse(self.text)

    def lines(self):
        return self.text.splitlines(keepends=True)

    def insert(self, after, text):
        """After the line of this number (0: at the top)."""
        v = self.lines()
        if v and not v[-1].endswith("\n"):
            v[-1] += "\n"
        v.insert(after, text)
        self.text = "".join(v)

    def replace(self, n, text):
        v = [l.encode() for l in self.lines()]
        head = b"".join(v[: n.lineno - 1]) + v[n.lineno - 1][: n.col_offset]
        tail = v[n.end_lineno - 1][n.end_col_offset :] + b"".join(v[n.end_lineno :])
        self.text = (head + text.encode() + tail).decode()

    def remove(self, n):
        v = self.lines()
        del v[n.lineno - 1 : n.end_lineno]
        self.text = "".join(v)

    def need(self, line, name):
        """An import, unless the name is there."""
        for n in self.tree.body:
            if isinstance(n, (ast.Import, ast.ImportFrom)) and any((a.asname or a.name) == name for a in n.names):
                return
        # (Beside its neighbours: from .models import A, B.)
        head = line.rsplit(" import ", 1)[0]
        for n in self.tree.body:
            if isinstance(n, ast.ImportFrom) and n.lineno == n.end_lineno:
                now = ast.get_source_segment(self.text, n)
                if now.startswith(head + " import ") and "(" not in now and "*" not in now and len(now) < 100:
                    return self.replace(n, f"{now}, {name}")
        last = 0
        for n in self.tree.body:
            doc = isinstance(n, ast.Expr) and isinstance(n.value, ast.Constant)
            if isinstance(n, (ast.Import, ast.ImportFrom)) or doc and last == 0:
                last = n.end_lineno
        self.insert(last, line + "\n")

    def append(self, text):
        self.text = (self.text.rstrip("\n") + "\n\n\n" if self.text.strip() else "") + text.rstrip("\n") + "\n"

    def write(self):
        ast.parse(self.text)
        self.path.parent.mkdir(parents=True, exist_ok=True)
        save(self.path, self.text.replace("\n", "\r\n") if self.crlf else self.text)


def kept(change, force):
    """Makes a change in files; when the project no longer loads, takes it back."""
    was = {}

    def source(path):
        path = Path(path)
        if path not in was:
            was[path] = path.read_bytes() if path.exists() else None
        return Source(path)

    def back():
        for p, b in was.items():
            if b is None:
                p.unlink(missing_ok=True)
            else:
                p.write_bytes(b)

    try:
        out = change(source) or {}
    except SyntaxError as e:
        back()
        raise Wrong(f"{e.msg}: {(e.text or '').strip()}")
    except BaseException:
        back()
        raise
    if not force:
        r = subprocess.run([sys.executable, "manage.py", "check"], cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace")
        if r.returncode:
            back()
            text = [l for l in r.stderr.splitlines() if l.strip()]
            errors = [l for l in text if re.match(r"\S+: \(|\s+HINT", l)] or text[-3:]
            raise Wrong("\n".join(errors), force=True)
    return {**out, "files": [str(p) for p in was]}


def imports(s, code):
    for word, line in [("models", "from django.db import models"), ("settings", "from django.conf import settings"), ("timezone", "from django.utils import timezone")]:
        if re.search(rf"\b{word}\.", code):
            s.need(line, word)


def do_field(q):
    """A field added (no "old"), changed, or removed (no "code")."""
    from django.apps import apps

    m = apps.get_model(q["model"])
    file = source_of(m) or None
    if not file:
        raise Wrong(f"{q['model']}: not the project's own")

    def change(source):
        s = source(file)
        cls = class_in(s.tree, m.__name__)
        there = {assigned(n): n for n in cls.body if assigned(n)}
        old, code = q.get("old"), q.get("code")
        line = there[old].lineno if old in there else 0
        if old and old not in there:
            raise Wrong(f"{old}: not in the class")
        if code:
            new = assigned(ast.parse(code).body[0])
            if not new or len(ast.parse(code).body) != 1:
                raise Wrong(f"not a field: {code}")
            if new != old and new in there:
                raise Wrong(f"{new}: is there already")
        if old and code:
            s.replace(there[old], code)
        elif old:
            if len(cls.body) == 1:
                s.replace(there[old], "pass")
            else:
                s.remove(there[old])
        else:
            fields = [n for n in cls.body if assigned(n) and isinstance(n.value, ast.Call)]
            first = cls.body[0]
            pad = " " * first.col_offset
            doc = isinstance(first, ast.Expr) and isinstance(first.value, ast.Constant)
            if fields:
                at = fields[-1].end_lineno
            elif doc or isinstance(first, ast.Pass):
                at = first.end_lineno
            else:
                at = first.lineno - 1 - len(getattr(first, "decorator_list", []))
            s.insert(at, f"{pad}{code}\n")
            line = at + 1
            if isinstance(first, ast.Pass):
                s.remove(class_in(s.tree, m.__name__).body[0])
                line -= 1
        imports(s, code or "")
        s.write()
        return {"file": file, "line": line}

    return kept(change, q.get("force"))


def do_model(q):
    """A new class at the end of the app's models."""
    from django.apps import apps

    app = apps.get_app_config(q["app"])
    name, code = q["name"], q["code"]
    if any(m.__name__.lower() == name.lower() for m in app.get_models()):
        raise Wrong(f"{name}: is there already")

    def change(source):
        base = Path(app.path)
        file = base / "models.py"
        if (base / "models").is_dir():
            # (A package: a file of its own, known to the package.)
            file = base / "models" / f"{name.lower()}.py"
            s = source(base / "models" / "__init__.py")
            s.need(f"from .{name.lower()} import {name}", name)
            s.write()
        s = source(file)
        imports(s, code)
        s.append(code)
        s.write()
        line = class_in(s.tree, name).lineno
        if q.get("admin") and apps.is_installed("django.contrib.admin"):
            a = source(base / "admin.py")
            a.need("from django.contrib import admin", "admin")
            a.need(f"from .models import {name}", name)
            columns = q.get("columns") or []
            a.append(f"@admin.register({name})\nclass {name}Admin(admin.ModelAdmin):\n" + (f"    list_display = {json.dumps(columns)}\n" if columns else "    pass\n"))
            a.write()
        return {"file": str(file), "line": line}

    return kept(change, q.get("force"))


def do_app(q):
    """A new app, known to the settings."""
    import importlib.util

    from django.conf import settings

    name = q["name"]
    if not name.isidentifier() or importlib.util.find_spec(name) or (ROOT / name).exists():
        raise Wrong(f"{name}: the name is taken or isn't fit")
    file = sys.modules[settings.SETTINGS_MODULE].__file__
    s = Source(file)
    known = next((n.value for n in s.tree.body if assigned(n) == "INSTALLED_APPS" and isinstance(n.value, ast.List)), None)
    if known is None:
        raise Wrong(f"{file}: no plain INSTALLED_APPS list")
    r = subprocess.run([sys.executable, "manage.py", "startapp", name], cwd=ROOT, capture_output=True, text=True)
    if r.returncode:
        raise Wrong(r.stderr.strip())
    if known.elts:
        end = known.elts[-1]
        rest = s.lines()[end.end_lineno - 1].encode()[end.end_col_offset :].decode()
        if known.end_lineno > end.end_lineno:
            if not rest.lstrip().startswith(","):
                s.replace(end, ast.get_source_segment(s.text, end) + ",")
            s.insert(end.end_lineno, f'{" " * end.col_offset}"{name}",\n')
        else:
            s.replace(end, f'{ast.get_source_segment(s.text, end)}, "{name}"')
    else:
        s.replace(known, f'["{name}"]')
    s.write()
    return {"file": str(ROOT / name / "models.py"), "line": 1}


# ---- migrations


def do_migration(q):
    """What makemigrations would write; its questions come back as answers wanted."""
    import datetime
    import io

    from django.core.management import CommandError, call_command
    from django.core.management.commands import makemigrations as made
    from django.db.migrations.questioner import MigrationQuestioner
    from django.db.models.fields import NOT_PROVIDED
    from django.utils import timezone

    answers = q.get("answers") or {}

    class Ask(Exception):
        pass

    def ask(key, **what):
        if key in answers:
            return answers[key]
        raise Ask({"key": key, **what})

    def value(kind, field, model):
        a = ask(f"{kind}:{model}.{field}", kind=kind, field=field, model=model)
        try:
            return eval(a, {}, {"datetime": datetime, "timezone": timezone})
        except Exception as e:
            raise Wrong(f"{a}: {type(e).__name__}: {e}")

    class Questioner(MigrationQuestioner):
        def __init__(self, *a, prompt_output=None, **k):
            super().__init__(*a, **k)

        def ask_initial(self, app_label):
            return True

        def ask_not_null_addition(self, field_name, model_name):
            return value("default", field_name, model_name)

        def ask_not_null_alteration(self, field_name, model_name):
            a = ask(f"alter:{model_name}.{field_name}", kind="alter", field=field_name, model=model_name)
            return NOT_PROVIDED if a == "" else value("alter", field_name, model_name)

        def ask_auto_now_add_addition(self, field_name, model_name):
            return timezone.now()

        def ask_unique_callable_default_addition(self, field_name, model_name):
            return ask(f"unique:{model_name}.{field_name}", kind="unique", field=field_name, model=model_name) and None

        def ask_rename(self, model_name, old_name, new_name, field_instance):
            return ask(f"rename:{model_name}.{old_name}>{new_name}", kind="rename", model=model_name, old=old_name, new=new_name) == "yes"

        def ask_rename_model(self, old_model_state, new_model_state):
            old, new = old_model_state.name, new_model_state.name
            return ask(f"rename:{old}>{new}", kind="rename", model=None, old=old, new=new) == "yes"

        def ask_merge(self, app_label):
            return True

    made.InteractiveMigrationQuestioner = Questioner
    out = io.StringIO()
    try:
        call_command("makemigrations", dry_run=not q.get("write"), verbosity=3, interactive=True, no_color=True, stdout=out, stderr=out)
    except Ask as e:
        return {"question": e.args[0]}
    except CommandError as e:
        raise Wrong(str(e))
    text = out.getvalue().strip()
    new = text if "Migrations for" in text else None
    return {"new": new, "pending": pending() if new is None or q.get("write") else []}


def pending():
    """The migrations not yet applied, with their SQL."""
    from django.db import connection
    from django.db.migrations.executor import MigrationExecutor

    # (One may have been written this very moment.)
    importlib.invalidate_caches()
    ex = MigrationExecutor(connection)
    out = []
    for m, back in ex.migration_plan(ex.loader.graph.leaf_nodes()):
        try:
            with connection.schema_editor(collect_sql=True, atomic=m.atomic) as ed:
                state = ex.loader.project_state((m.app_label, m.name), at_end=False)
                m.apply(state, ed, collect_sql=True)
            sql = "\n".join(ed.collected_sql)
        except Exception as e:
            sql = f"-- {type(e).__name__}: {e}"
        out.append({"name": f"{m.app_label}.{m.name}", "sql": sql, "what": [str(o.describe()) for o in m.operations], "loses": any(type(o).__name__ in ("DeleteModel", "RemoveField") for o in m.operations)})
    return out


def main():
    real = os.dup(1)
    # (What the project prints goes with the answer, not into it.)
    os.dup2(2, 1)
    import io

    prints = sys.stdout = io.StringIO()
    q = json.loads(sys.stdin.buffer.read().decode("utf-8"))
    try:
        setup()
        a = globals()["do_" + q["do"]](q)
    except Wrong as e:
        a = {"error": str(e), **e.more}
    except Exception as e:
        a = {"error": f"{type(e).__name__}: {e}", "trace": traceback.format_exc()}
    a["printed"] = prints.getvalue()[-20000:]
    with os.fdopen(real, "wb") as f:
        f.write(json.dumps(a, ensure_ascii=False).encode("utf-8", "replace"))


main()
