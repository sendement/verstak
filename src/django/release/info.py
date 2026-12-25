"""What a release needs to know of the project; with a path, a copy of its SQLite base goes there."""

import json
import os
import re
import sys
from pathlib import Path

ROOT = Path.cwd()
sys.path.insert(0, str(ROOT))
found = re.search(r"DJANGO_SETTINGS_MODULE['\"],\s*['\"]([\w.]+)", (ROOT / "manage.py").read_text(encoding="utf-8"))
os.environ.setdefault("DJANGO_SETTINGS_MODULE", found[1] if found else "config.settings")

import django
from django.conf import settings

django.setup()


def inside(p):
    try:
        return Path(p).resolve().relative_to(ROOT.resolve()).as_posix() if p else None
    except ValueError:
        return None


db = settings.DATABASES["default"]
engine = next((k for k in ("sqlite", "postgresql", "mysql") if k in db["ENGINE"]), db["ENGINE"])
base = None
if engine == "sqlite" and len(sys.argv) > 1 and Path(str(db["NAME"])).is_file():
    import sqlite3

    # (By the base's own means: it may be in use.)
    a, b = sqlite3.connect(f"file:{db['NAME']}?mode=ro", uri=True), sqlite3.connect(sys.argv[1])
    a.backup(b)
    a.close()
    b.close()
    base = Path(str(db["NAME"])).name
dirs = [d[1] if isinstance(d, (list, tuple)) else d for d in settings.STATICFILES_DIRS]
print(json.dumps({
    "settings": os.environ["DJANGO_SETTINGS_MODULE"],
    "wsgi": settings.WSGI_APPLICATION or "django.core.wsgi.get_wsgi_application()",
    "engine": engine,
    "db_name": str(db["NAME"]) if engine != "sqlite" else "",
    "db_host": db.get("HOST") or "",
    "db_port": str(db.get("PORT") or ""),
    "base": base,
    "static": settings.STATIC_URL or "/static/",
    "media": settings.MEDIA_URL if settings.MEDIA_URL not in ("", "/") else "/media/",
    "static_dirs": [x for x in map(inside, dirs) if x],
    "made": [x for x in (inside(settings.STATIC_ROOT), inside(settings.MEDIA_ROOT)) if x and x != "."],
    "media_dir": inside(settings.MEDIA_ROOT),
    "python": "%d.%d" % sys.version_info[:2],
}))
