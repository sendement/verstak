"""Makes the administrator, unless the database has one of this name."""

import os
import sys

sys.path.insert(0, os.getcwd())
os.environ.setdefault("DJANGO_SETTINGS_MODULE", "config.settings")

import django

django.setup()

from django.contrib.auth import get_user_model

User = get_user_model()
name = os.environ["VERSTAK_ADMIN"]
if User.objects.filter(**{User.USERNAME_FIELD: name}).exists():
    print(f"{name} is there already, the password is as it was")
else:
    User.objects.create_superuser(name, "", os.environ["DJANGO_SUPERUSER_PASSWORD"])
    print(f"{name} created")
