"""Settings kept outside the code: the environment, then the .env file."""

import os
from pathlib import Path

_file = Path(__file__).resolve().parent.parent / ".env"
_values = {}
if _file.exists():
    for _line in _file.read_text(encoding="utf-8").splitlines():
        if "=" in _line and not _line.lstrip().startswith("#"):
            _key, _value = _line.split("=", 1)
            _values[_key.strip()] = _value


def env(name, default=None):
    value = os.environ.get(name, _values.get(name, default))
    if value is None:
        raise RuntimeError(f"{name} is not set: add it to {_file}")
    return value


def env_list(name, default=""):
    return [v.strip() for v in env(name, default).split(",") if v.strip()]
