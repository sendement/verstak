"""The project's settings as they are on a server. Made by Verstak for the release."""

import os
from pathlib import Path

if os.environ.get("SITE_ENV"):
    for _line in Path(os.environ["SITE_ENV"]).read_text(encoding="utf-8").splitlines():
        if "=" in _line and not _line.lstrip().startswith("#"):
            _key, _value = _line.split("=", 1)
            os.environ.setdefault(_key.strip(), _value)
os.environ["DEBUG"] = "0"

from @SETTINGS@ import *  # noqa: E402, F403

DEBUG = False
SECRET_KEY = os.environ["SECRET_KEY"]
ALLOWED_HOSTS = os.environ["ALLOWED_HOSTS"].split(",")

for _db in DATABASES.values():  # noqa: F405
    if "sqlite" in _db["ENGINE"]:
        _db["NAME"] = Path(os.environ["SITE_DATA"]) / Path(str(_db["NAME"])).name
        _db.setdefault("OPTIONS", {}).setdefault("timeout", 20)
if "sqlite" not in DATABASES["default"]["ENGINE"]:  # noqa: F405
    for _key in ("NAME", "USER", "PASSWORD", "HOST", "PORT"):
        if os.environ.get(f"DB_{_key}"):
            DATABASES["default"][_key] = os.environ[f"DB_{_key}"]  # noqa: F405

STATIC_URL = "@STATIC_URL@"
STATIC_ROOT = os.environ["SITE_STATIC"]
MEDIA_URL = "@MEDIA_URL@"
MEDIA_ROOT = os.environ["SITE_MEDIA"]

# The web server says how the visitor came; only it can reach the app.
if os.environ.get("HTTPS") == "1":
    SECURE_PROXY_SSL_HEADER = ("HTTP_X_FORWARDED_PROTO", "https")
    SESSION_COOKIE_SECURE = True
    CSRF_COOKIE_SECURE = True
    CSRF_TRUSTED_ORIGINS = [f"https://{h}" for h in ALLOWED_HOSTS]

if not globals().get("LOGGING"):
    # (Without it an error on the site leaves no trace.)
    LOGGING = {
        "version": 1,
        "disable_existing_loggers": False,
        "handlers": {"console": {"class": "logging.StreamHandler"}},
        "root": {"handlers": ["console"], "level": "INFO"},
        "loggers": {"django": {"handlers": ["console"], "level": "INFO", "propagate": False}},
    }
