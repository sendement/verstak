"""Makes the project's database when the server hasn't got it."""

import os
import sys

sys.path.insert(0, os.getcwd())
os.environ.setdefault("DJANGO_SETTINGS_MODULE", "config.settings")

import django
from django.conf import settings

django.setup()
db = settings.DATABASES["default"]
name = db["NAME"]
if "postgresql" in db["ENGINE"]:
    import psycopg
    from psycopg import sql

    where = dict(host=db["HOST"], port=db["PORT"], user=db["USER"], password=db["PASSWORD"], connect_timeout=8)
    with psycopg.connect(dbname="postgres", autocommit=True, **where) as c:
        if c.execute("select 1 from pg_database where datname = %s", [name]).fetchone():
            print(f"{name} is there already")
        else:
            c.execute(sql.SQL("create database {}").format(sql.Identifier(name)))
            print(f"{name} created")
elif "mysql" in db["ENGINE"]:
    import MySQLdb

    c = MySQLdb.connect(host=db["HOST"], port=int(db["PORT"]), user=db["USER"], password=db["PASSWORD"], connect_timeout=8)
    c.cursor().execute("create database if not exists `%s` character set utf8mb4" % name.replace("`", "``"))
    print(f"{name} is ready")
