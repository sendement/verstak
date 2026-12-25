#!/bin/sh
# Inside the app's container.
set -e
if [ "$(id -u)" = 0 ]; then
    # (A volume belongs to whichever container came to it first.)
    for d in data static media; do
        [ "$(stat -c %U "/site/$d")" = site ] || chown -R site: "/site/$d"
    done
    exec setpriv --reuid=site --regid=site --init-groups sh "$0"
fi
if [ -d /site/seed ] && [ ! -e /site/data/.seeded ]; then
    if [ -d /site/seed/data ]; then cp -rn /site/seed/data/. /site/data/; fi
    if [ -d /site/seed/media ]; then cp -rn /site/seed/media/. /site/media/; fi
    touch /site/data/.seeded
fi
python manage.py migrate --noinput
python manage.py collectstatic --noinput
exec python -m gunicorn "$WSGI" --bind 0.0.0.0:8000 --workers "${WORKERS:-3}" --worker-tmp-dir /dev/shm --access-logfile -
