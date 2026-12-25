"""Sets the project up after a clone: python bootstrap.py

Makes .venv, installs requirements.txt, writes .env, prepares the database.
Needs nothing but Python (and uses uv when it is there).

python bootstrap.py --docker: writes .env and starts the site in containers,
without .venv (when the project has a compose.yaml).
"""

import os
import secrets
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
VENV = ROOT / ".venv"
PYTHON = VENV / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
WANTED = (ROOT / ".python-version").read_text().strip()
COMPOSE = ROOT / "compose.yaml"
# The database is in a container of the project's own.
OWN_DB = COMPOSE.exists() and "\n  db:\n" in COMPOSE.read_text(encoding="utf-8")
WAIT = """
import os, sys, time
sys.path.insert(0, os.getcwd())
os.environ.setdefault("DJANGO_SETTINGS_MODULE", "config.settings")
import django
django.setup()
from django.db import connection
for i in range(180):
    try:
        connection.ensure_connection()
        break
    except Exception as e:
        error = e
        time.sleep(0.5)
else:
    sys.exit(str(error))
"""


def run(*args):
    print("$", *[a for a in args if a != WAIT], flush=True)
    subprocess.run([str(a) for a in args], cwd=ROOT, check=True)


def compose():
    if os.environ.get("COMPOSE"):
        return os.environ["COMPOSE"].split()
    for c in (["docker", "compose"], ["docker-compose"], ["podman", "compose"], ["podman-compose"]):
        if shutil.which(c[0]) and subprocess.run([*c, "version"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
            return c
    sys.exit("Docker with Compose is needed: https://docs.docker.com/get-started/get-docker/")


def write_env():
    """False: the database's access has to be written by hand."""
    env = ROOT / ".env"
    if env.exists():
        return True
    text = (ROOT / ".env.example").read_text(encoding="utf-8")
    text = text.replace("SECRET_KEY=", "SECRET_KEY=" + secrets.token_urlsafe(50), 1)
    if OWN_DB:
        text = text.replace("DB_PASSWORD=", "DB_PASSWORD=" + secrets.token_hex(16), 1)
    # (Files made in a container are the user's own; Podman sees to it itself.)
    if "APP_USER=" in text and sys.platform == "linux" and shutil.which("docker"):
        text = text.replace("APP_USER=", f"APP_USER={os.getuid()}:{os.getgid()}", 1)
    env.write_text(text, encoding="utf-8")
    return OWN_DB or "DB_PASSWORD=" not in text


def main():
    if not write_env():
        sys.exit("Write the database's name and password into .env, then run this again.")
    if "--docker" in sys.argv[1:]:
        if not COMPOSE.exists():
            sys.exit("The project has no compose.yaml.")
        run(*compose(), "up", "--build")
        return
    uv = shutil.which("uv")
    if not PYTHON.exists():
        if uv:
            run(uv, "venv", "--seed", "--python", WANTED, VENV)
        else:
            if "%d.%d" % sys.version_info[:2] != WANTED:
                print(f"The project was made with Python {WANTED}, this is {sys.version.split()[0]}.")
            run(sys.executable, "-m", "venv", VENV)
    if uv:
        run(uv, "pip", "install", "--python", PYTHON, "-r", "requirements.txt")
    else:
        run(PYTHON, "-m", "pip", "install", "-r", "requirements.txt")
    if OWN_DB:
        run(*compose(), "up", "-d", "db")
        run(PYTHON, "-c", WAIT)
    run(PYTHON, "manage.py", "migrate")
    print("\nReady. An administrator:  manage.py createsuperuser\nStart:  manage.py runserver")


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as e:
        sys.exit(e.returncode)
    except KeyboardInterrupt:
        pass
