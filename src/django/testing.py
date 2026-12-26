"""The project's tests for the IDE: run as `manage.py test` or pytest would,
with news of every test on the output, a line of JSON after a mark.

python -c SCRIPT django|pytest list|run [options and labels]
"""

import inspect
import json
import os
import re
import sys
import time
import unittest
from pathlib import Path

ROOT = Path.cwd().resolve()
MARK = "@@verstak@@"
KIND, LISTING, ARGS = sys.argv[1], sys.argv[2] == "list", sys.argv[3:]
# (One stream, in the order it's written; the news go past whatever the tests
# put in the place of sys.stdout.)
os.dup2(1, 2)
OUT = os.dup(1)


def tell(event, **more):
    for s in (sys.stdout, sys.stderr):
        try:
            s.flush()
        except Exception:
            pass
    b = (MARK + json.dumps({"e": event, **more}) + "\n").encode()
    while b:
        b = b[os.write(OUT, b) :]


def rel(path):
    try:
        return Path(path).resolve().relative_to(ROOT).as_posix()
    except (ValueError, OSError):
        return str(path)


def root_first():
    # (With PYTHONSAFEPATH there's no place for the script's folder.)
    if sys.path and sys.path[0] == "":
        del sys.path[0]
    sys.path.insert(0, str(ROOT))


def own(path):
    try:
        parts = Path(path).resolve().relative_to(ROOT).parts
    except (ValueError, OSError):
        return False
    return not any(p in ("site-packages", "node_modules") or p.startswith((".", "<")) for p in parts)


def short(text):
    return next((s.strip() for s in str(text).splitlines() if s.strip()), "")[:400]


def last(text):
    return next((s.strip() for s in reversed(str(text).splitlines()) if s.strip()), "?")[:400]


# ---- Django


def file_of(module):
    """The file of a module that couldn't be imported."""
    at = ROOT.joinpath(*module.split("."))
    for p in (at.with_suffix(".py"), at / "__init__.py"):
        if p.is_file():
            return p.relative_to(ROOT).as_posix()
    return None


def at(cls, name=None):
    file = getattr(sys.modules.get(cls.__module__), "__file__", None) or cls.__module__
    return [rel(file), *cls.__qualname__.split("."), *([name] if name else [])]


def class_at(dotted):
    """shop.tests.PagesTest of `setUpClass (shop.tests.PagesTest)`."""
    parts = dotted.split(".")
    for n in range(len(parts), 0, -1):
        m = sys.modules.get(".".join(parts[:n]))
        if m is not None and getattr(m, "__file__", None):
            return [rel(m.__file__), *parts[n:]]
    return [dotted]


def where(test):
    if type(test).__name__ in ("_FailedTest", "ModuleImportFailure"):
        name = test._testMethodName
        # (Asked for by its name, it's called by the last part of it.)
        asked = [a for a in ARGS if a.endswith("." + name)]
        return [next((f for f in map(file_of, [name, *asked]) if f), name)]
    if not isinstance(test, unittest.TestCase):
        # (Not a test: what stands for setUpClass and the like.)
        found = re.search(r"\(([\w.]+)\)", str(test))
        return class_at(found[1]) if found else [str(test)]
    return at(type(test), getattr(test, "_testMethodName", str(test)))


def line_of(test):
    try:
        return inspect.unwrap(getattr(type(test), test._testMethodName)).__code__.co_firstlineno
    except Exception:
        return 0


def every(suite):
    try:
        inside = list(suite)
    except TypeError:
        yield suite
        return
    for t in inside:
        yield from every(t)


def label(test):
    c = type(test)
    return f"{c.__module__}.{c.__qualname__}.{getattr(test, '_testMethodName', '')}"


def places(tb):
    v = []
    while tb is not None:
        f = tb.tb_frame.f_code.co_filename
        if own(f):
            v.append([rel(f), tb.tb_lineno])
        tb = tb.tb_next
    return v


class Tell:
    """Mixed into the project's own class of results."""

    def __init__(self, *a, **k):
        super().__init__(*a, **k)
        self.dots = self.showAll = False
        self._from = self._took = None

    def startTest(self, test):
        self._from, self._took = time.perf_counter(), None
        tell("start", at=where(test))
        super().startTest(test)

    def stopTest(self, test):
        super().stopTest(test)
        took = self._took
        if took is None and self._from is not None:
            took = time.perf_counter() - self._from
        tell("stop", at=where(test), time=took)

    def addDuration(self, test, elapsed):
        self._took = elapsed
        up = getattr(super(), "addDuration", None)
        if up:
            up(test, elapsed)

    def _bad(self, test, err, error, sub=None):
        try:
            text = self._exc_info_to_string(err, test)
        except Exception:
            text = str(err[1])
        name = getattr(err[0], "__name__", str(err[0]))
        said = short(err[1])
        if error or not said:
            said = f"{name}: {said}" if said else name
        if type(test).__name__ == "_FailedTest":
            said = last(err[1])
        tell("fail", at=where(test), error=error, message=f"{sub} {said}" if sub else said, text=text, places=places(err[2]))

    def addSuccess(self, test):
        super().addSuccess(test)
        tell("ok", at=where(test))

    def addFailure(self, test, err):
        super().addFailure(test, err)
        self._bad(test, err, False)

    def addError(self, test, err):
        super().addError(test, err)
        self._bad(test, err, True)

    def addSubTest(self, test, subtest, err):
        super().addSubTest(test, subtest, err)
        if err is not None:
            self._bad(test, err, not issubclass(err[0], test.failureException), re.sub(r"\[<object object at \w+>\] ", "", subtest._subDescription()))

    def addSkip(self, test, reason):
        super().addSkip(test, reason)
        tell("skip", at=where(test), message=short(reason))

    def addExpectedFailure(self, test, err):
        super().addExpectedFailure(test, err)
        tell("ok", at=where(test))

    def addUnexpectedSuccess(self, test):
        super().addUnexpectedSuccess(test)
        tell("fail", at=where(test), error=False, message="unexpected success", text="", places=[])


def runner(base):
    class Runner(base):
        def get_resultclass(self):
            up = super().get_resultclass() if hasattr(base, "get_resultclass") else None
            return type("Result", (Tell, up or unittest.TextTestResult), {})

        def run_suite(self, suite, **kwargs):
            self.plan(suite)
            return super().run_suite(suite, **kwargs)

        def plan(self, suite):
            all_ = [t for t in every(suite) if type(t).__name__ != "_FailedTest"]
            tell("plan", tests=[{"at": where(t), "run": label(t), "line": line_of(t)} for t in all_])

        def run_tests(self, labels, *a, **k):
            if not LISTING:
                return super().run_tests(labels, *a, **k)
            self.setup_test_environment()
            suite = self.build_suite(labels)
            self.plan(suite)
            for t in every(suite):
                if type(t).__name__ == "_FailedTest":
                    text = str(t._exception).strip()
                    tell("fail", at=where(t), error=True, message=last(text), text=text, places=[])
            self.teardown_test_environment()
            return 0

    return Runner


def with_django():
    import runpy

    from django.core import management

    fetch = management.ManagementUtility.fetch_command

    def fetch_command(self, name):
        command = fetch(self, name)
        if name == "test":
            from django.test import utils

            real = utils.get_runner

            def get_runner(*a, **k):
                return runner(real(*a, **k))

            for m in [utils, *(sys.modules.get(c.__module__) for c in type(command).__mro__)]:
                if getattr(m, "get_runner", None) is real:
                    m.get_runner = get_runner
        return command

    management.ManagementUtility.fetch_command = fetch_command
    root_first()
    sys.argv = ["manage.py", "test", "--noinput", *ARGS]
    runpy.run_path("manage.py", run_name="__main__")


# ---- pytest


class Plugin:
    def __init__(self):
        self.root = ROOT

    def pytest_configure(self, config):
        self.root = Path(getattr(config, "rootpath", None) or str(config.rootdir))

    def at(self, nodeid):
        # (In the brackets there may be anything.)
        name, sign, rest = nodeid.partition("[")
        parts = [p for p in name.split("::") if p != "()"]
        parts[-1] += sign + rest
        parts[0] = rel(self.root / parts[0])
        return parts

    def label(self, nodeid):
        v = self.at(nodeid)
        return "::".join(v)

    def pytest_collection_finish(self, session):
        tests = [{"at": self.at(i.nodeid), "run": self.label(i.nodeid), "line": (i.location[1] or 0) + 1} for i in session.items]
        if tests or not hasattr(session.config, "workerinput"):
            tell("plan", tests=tests)

    def pytest_collectreport(self, report):
        if report.failed:
            self.bad(report, report.nodeid, True)

    def pytest_runtest_logstart(self, nodeid, location):
        tell("start", at=self.at(nodeid))

    def pytest_runtest_logfinish(self, nodeid, location):
        tell("stop", at=self.at(nodeid))

    def pytest_runtest_logreport(self, report):
        if report.failed:
            self.bad(report, report.nodeid, report.when != "call")
        elif report.skipped:
            why = report.longrepr[2] if isinstance(report.longrepr, tuple) else str(getattr(report, "wasxfail", ""))
            expected = hasattr(report, "wasxfail")
            tell("ok" if expected else "skip", at=self.at(report.nodeid), message=short(why.replace("Skipped: ", "", 1)))
        elif report.when == "call":
            tell("ok", at=self.at(report.nodeid), time=report.duration)

    def bad(self, report, nodeid, error):
        said, where_ = "", []
        r = report.longrepr
        for e in getattr(getattr(r, "reprtraceback", None), "reprentries", None) or []:
            loc = getattr(e, "reprfileloc", None)
            if loc is not None and own(ROOT / loc.path):
                where_.append([rel(ROOT / loc.path), loc.lineno])
        crash = getattr(r, "reprcrash", None)
        text = getattr(report, "longreprtext", "") or str(r or "")
        if crash is not None:
            said = crash.message
        else:
            lines = [s[1:].strip() for s in text.splitlines() if s.startswith("E ")]
            said = lines[-1] if lines else text
        for name in ("AssertionError: ", "Failed: "):
            said = said[len(name) :] if said.startswith(name) else said
        out = "\n".join(s.strip("\n") for name, s in report.sections if s.strip())
        v = self.at(nodeid)
        tell("fail", at=v, error=error, message=short(said), text=text, places=where_, out=out, time=getattr(report, "duration", None))


def with_pytest():
    import pytest

    root_first()
    args = ["--color=no", *(["--collect-only", "-q"] if LISTING else ["--continue-on-collection-errors"]), *ARGS]
    code = pytest.main(args, plugins=[Plugin()])
    # (Nothing found isn't a failure.)
    sys.exit(0 if code == 5 else int(code))


if KIND == "pytest":
    with_pytest()
else:
    with_django()
