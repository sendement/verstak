"""Waits until the project's database answers."""

import os
import sys
import time

sys.path.insert(0, os.getcwd())
os.environ.setdefault("DJANGO_SETTINGS_MODULE", "config.settings")

import django

django.setup()

from django.db import connection

end = time.time() + 90
told = None
while True:
    try:
        connection.ensure_connection()
        break
    except Exception as e:
        if time.time() > end:
            sys.exit("the database doesn't answer")
        if str(e) != told:
            told = str(e)
            print(told, flush=True)
        time.sleep(0.5)
print("the database answers")
