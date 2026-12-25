#!/bin/sh
# Starts the site in containers, or updates it: ./docker.sh
# manage.py of the site: ./docker.sh manage createsuperuser
set -eu
cd "$(dirname "$0")"
. ./site.conf

t() { if [ "$RU" = 1 ]; then printf '%s' "$1"; else printf '%s' "$2"; fi; }
say() { printf '\n== %s\n' "$*"; }
die() { printf '\n%s\n' "$*" >&2; exit 1; }

if [ -n "${COMPOSE:-}" ]; then :
elif docker compose version >/dev/null 2>&1; then COMPOSE="docker compose"
elif command -v docker-compose >/dev/null 2>&1; then COMPOSE=docker-compose
elif command -v podman-compose >/dev/null 2>&1; then COMPOSE=podman-compose
else die "$(t 'Нужен Docker с Compose (или podman-compose):' 'Docker with Compose (or podman-compose) is needed:') https://docs.docker.com/engine/install/"; fi

if [ "${1:-}" = manage ]; then
    shift
    exec $COMPOSE exec -u site app python manage.py "$@"
fi

random() { head -c "$1" /dev/urandom | od -An -tx1 | tr -d ' \n'; }
get() { sed -n "s/^$1=//p" site.env | head -n1; }
put() {
    { grep -v "^$1=" site.env || true; printf '%s=%s\n' "$1" "$2"; } >site.env.new
    chmod 600 site.env.new
    mv site.env.new site.env
}
if [ ! -f site.env ]; then
    (umask 077; echo "# $(t 'Секреты и настройки сайта. Знак $ пишите как $$. После правки: ./docker.sh' 'The site: secrets and settings. Write $ as $$. After a change: ./docker.sh')" >site.env)
    put SECRET_KEY "$(random 40)"
    put HTTPS 0
fi
put ALLOWED_HOSTS "$(echo "$HOSTS" | tr ' ' ',')"
if [ "$DB" != sqlite ]; then
    if [ "$DB_HERE" = 1 ]; then
        if [ -z "$(get DB_PASSWORD)" ]; then put DB_PASSWORD "$(random 20)"; fi
        n=$(echo "$NAME" | tr - _)
        put DB_NAME "$n"
        put DB_USER "$n"
        put DB_HOST db
        put DB_PORT "$([ "$DB" = mysql ] && echo 3306 || echo 5432)"
        p=$(get DB_PASSWORD)
        (
            umask 077
            if [ "$DB" = mysql ]; then
                printf 'MYSQL_DATABASE=%s\nMYSQL_USER=%s\nMYSQL_PASSWORD=%s\nMYSQL_RANDOM_ROOT_PASSWORD=1\n' "$n" "$n" "$p"
            else
                printf 'POSTGRES_DB=%s\nPOSTGRES_USER=%s\nPOSTGRES_PASSWORD=%s\n' "$n" "$n" "$p"
            fi >db.env
        )
    elif [ -z "$(get DB_USER)" ]; then
        put DB_NAME "$DB_DEFAULT_NAME"
        put DB_HOST "$DB_DEFAULT_HOST"
        put DB_PORT "$DB_DEFAULT_PORT"
        put DB_USER ''
        put DB_PASSWORD ''
        die "$(t 'Впишите доступ к базе (DB_HOST, DB_NAME, DB_USER, DB_PASSWORD) в site.env и запустите ещё раз.' "Write the database's access (DB_HOST, DB_NAME, DB_USER, DB_PASSWORD) into site.env and run this again.")"
    fi
fi

render() { # http | https
    aliases=
    for h in $HOSTS; do
        if [ "$h" != "$MAIN" ]; then aliases="$aliases ServerAlias $h"; fi
    done
    mkdir -p web/live
    listen=
    # (The image's own configuration listens on 80.)
    if [ "$1" = https ]; then listen="Listen 443"; fi
    sed -e "/@BODY@/{r web/$WEB-body.conf
d}" "web/$WEB-$1.conf" | sed \
        -e "s|@LISTEN@|$listen|" -e "s|@ALIASES@|$(echo "$aliases" | sed 's/ ServerAlias/\\n    ServerAlias/g')|" \
        -e "s|@HOSTS@|$HOSTS|g" -e "s|@MAIN@|$MAIN|g" -e "s|@PORT@|80|g" -e "s|@APP@|app:8000|g" \
        -e "s|@STATIC_URL@|$STATIC_URL|g" -e "s|@MEDIA_URL@|$MEDIA_URL|g" \
        -e "s|@STATIC@|/site/static|g" -e "s|@MEDIA@|/site/media|g" -e "s|@ACME@|/site/acme|g" \
        -e "s|@CERT@|/etc/letsencrypt/live/$MAIN|g" -e '/listen \[::\]/d' >web/live/site.conf
}
cert() { [ "$HTTPS" = 1 ] && $COMPOSE run --rm --entrypoint "test -f /etc/letsencrypt/live/$MAIN/fullchain.pem" certbot >/dev/null 2>&1; }
answers() {
    i=0
    while [ $i -lt 90 ]; do
        code=$(curl -s -o /dev/null -m 5 -w '%{http_code}' -H "Host: $MAIN" "http://127.0.0.1:$PORT/" || true)
        case "$code" in 000 | 502 | 503) sleep 1 ;; *) break ;; esac
        i=$((i + 1))
    done
    echo "$code"
}

say "$(t 'Сборка и запуск' 'Building and starting')"
if cert; then render https; put HTTPS 1; else render http; put HTTPS 0; fi
$COMPOSE build app
$COMPOSE up -d
# (The settings may have changed, the container not.)
$COMPOSE restart web >/dev/null 2>&1 || true

if [ "$HTTPS" = 1 ] && [ "$(get HTTPS)" = 0 ]; then
    say "$(t 'Сертификат' 'Certificate') Let's Encrypt"
    answers >/dev/null
    names=
    for h in $HOSTS; do names="$names -d $h"; done
    mail=--register-unsafely-without-email
    if [ -n "$EMAIL" ]; then mail="-m $EMAIL"; fi
    if $COMPOSE run --rm --entrypoint "certbot certonly -n --agree-tos --webroot -w /site/acme --cert-name $MAIN $names $mail" certbot; then
        render https
        put HTTPS 1
        $COMPOSE up -d
        $COMPOSE restart web
        # (Through the app itself: the web server only sends to HTTPS here.)
        i=0
        while [ $i -lt 60 ] && ! $COMPOSE exec -T app python -c "import urllib.request as u; u.urlopen(u.Request('http://127.0.0.1:8000$STATIC_URL', headers={'Host': '$MAIN'}))" 2>&1 | grep -q 'HTTP Error'; do i=$((i + 1)); sleep 1; done
    else
        echo "$(t 'Сертификат не получен: имя должно указывать на этот сервер, порт 80 — быть открыт снаружи. Сайт пока работает по HTTP; исправьте и запустите ещё раз.' 'No certificate: the name must point at this server and port 80 be open from outside. The site works by HTTP for now; put it right and run this again.')" >&2
    fi
fi

if command -v curl >/dev/null 2>&1; then
    code=$(answers)
    case "$code" in 000 | 5*)
        $COMPOSE logs app 2>&1 | tail -n 40 >&2
        die "$(t 'Сайт не отвечает, код' 'The site does not answer, code') $code" ;;
    esac
fi
url=http://$MAIN
if [ "$PORT" != 80 ]; then url="$url:$PORT"; fi
if [ "$(get HTTPS)" = 1 ]; then url=https://$MAIN; fi
say "$(t 'Готово:' 'Done:') $url"
echo "$(t 'Администратор:' 'Administrator:')  ./docker.sh manage createsuperuser"
echo "$(t 'Журнал:' 'Log:')  $COMPOSE logs -f app"
echo "$(t 'Остановить:' 'Stop:')  $COMPOSE down"
