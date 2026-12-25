"""Sets the project up after a clone: python bootstrap.py

Makes .venv, installs requirements.txt, writes .env, prepares the database.
Needs nothing but Python (and uses uv when it is there).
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


def run(*args):
    print("$", *args, flush=True)
    subprocess.run([str(a) for a in args], cwd=ROOT, check=True)


def main():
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

    env = ROOT / ".env"
    if not env.exists():
        text = (ROOT / ".env.example").read_text(encoding="utf-8")
        env.write_text(text.replace("SECRET_KEY=", "SECRET_KEY=" + secrets.token_urlsafe(50), 1), encoding="utf-8")
        if "DB_PASSWORD=" in text:
            sys.exit("Write the database's name and password into .env, then run this again.")
    run(PYTHON, "manage.py", "migrate")
    print("\nReady. An administrator:  manage.py createsuperuser\nStart:  manage.py runserver")


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as e:
        sys.exit(e.returncode)
