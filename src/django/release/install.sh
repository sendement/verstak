#!/usr/bin/env bash
# Installs the site on this server, or updates it: sudo ./install.sh
# The site goes to /srv/<name>; its data stays there through updates.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
. ./site.conf

t() { if [ "$RU" = 1 ]; then printf '%s' "$1"; else printf '%s' "$2"; fi; }
say() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
warn() { printf '\033[33m%s\033[0m\n' "$*" >&2; }
die() { printf '\n\033[31m%s\033[0m\n' "$*" >&2; exit 1; }

[ "$(id -u)" = 0 ] || die "$(t 'Нужны права администратора:' 'Root is needed:') sudo ./install.sh"
[ -d /run/systemd/system ] || die "$(t 'Нужен Linux с systemd. Для контейнеров есть docker.sh.' 'A Linux with systemd is needed. For containers there is docker.sh.')"

ROOT=/srv/$NAME
ENV=$ROOT/site.env
OWNER=site-$NAME
UNIT=site-$NAME
ACME=$ROOT/acme
CERT=/etc/letsencrypt/live/$MAIN
NEW=$ROOT/releases/$(date +%Y%m%d-%H%M%S)
if [ -e "$ROOT" ] && [ ! -f "$ENV" ] && [ ! -f "$ROOT/.verstak" ]; then
    die "$ROOT $(t 'уже занята чем-то другим' 'is taken by something else')"
fi
FIRST=1
[ ! -e "$ROOT/current" ] || FIRST=0

# ---- packages

pkg() {
    if command -v apt-get >/dev/null; then
        export DEBIAN_FRONTEND=noninteractive
        [ -n "${UPDATED:-}" ] || { apt-get update -q; UPDATED=1; }
        apt-get install -y -q --no-install-recommends "$@"
    elif command -v dnf >/dev/null; then dnf install -y -q "$@"
    elif command -v pacman >/dev/null; then pacman -S --needed --noconfirm "$@"
    else die "$(t 'Незнакомый дистрибутив. Поставьте сами:' 'An unknown distribution. Install yourself:') $*"; fi
}
have() { command -v "$1" >/dev/null 2>&1; }
# The package's name: Debian's, Fedora's, Arch's.
by() { if have apt-get; then echo "$1"; elif have dnf; then echo "$2"; else echo "$3"; fi; }

say "$(t 'Программы' 'Programs')"
need=()
have curl || need+=(curl)
have tar || need+=(tar)
have runuser || need+=(util-linux)
[ -e /etc/ssl/certs/ca-certificates.crt ] || [ -e /etc/pki/tls/certs/ca-bundle.crt ] || need+=(ca-certificates)
if [ "$WEB" = nginx ]; then
    WEB_UNIT=nginx
    have nginx || need+=(nginx)
else
    WEB_UNIT=$(by apache2 httpd httpd)
    have apache2ctl || have httpd || need+=("$(by apache2 httpd apache)")
    if have dnf && [ "$HTTPS" = 1 ]; then need+=(mod_ssl); fi
fi
if [ "$DB" = postgresql ] && [ "$DB_HERE" = 1 ] && ! have psql; then
    # shellcheck disable=SC2207
    need+=($(by postgresql "postgresql-server" postgresql))
fi
if [ "$DB" = mysql ]; then
    if [ "$DB_HERE" = 1 ] && ! have mariadb && ! have mysql; then need+=("$(by mariadb-server mariadb-server mariadb)"); fi
    # (mysqlclient is built here.)
    # shellcheck disable=SC2207
    need+=($(by "gcc libc6-dev pkg-config default-libmysqlclient-dev" "gcc pkgconf mariadb-connector-c-devel" "gcc pkgconf mariadb-libs"))
fi
if [ ${#need[@]} -gt 0 ]; then pkg "${need[@]}"; fi

# Who sits on the port: another web server would make this one fail.
if have ss; then
    who=$(ss -Hltnp "sport = :$PORT" 2>/dev/null | grep -oE '"[^"]+"' | tr -d '"' | sort -u | grep -vxE 'nginx|apache2|httpd|systemd' || true)
    other=$([ "$WEB" = nginx ] && echo 'apache2|httpd' || echo nginx)
    who2=$(ss -Hltnp "sport = :$PORT" 2>/dev/null | grep -oE "\"($other)\"" | tr -d '"' | sort -u || true)
    [ -z "$who$who2" ] || die "$(t 'Порт занят другой программой:' 'The port is taken by another program:') $PORT — $who$who2"
fi

# ---- folders, the user, secrets

say "$ROOT"
nologin=$(command -v nologin || echo /bin/false)
id "$OWNER" >/dev/null 2>&1 || useradd --system --user-group --home-dir "$ROOT" --no-create-home --shell "$nologin" "$OWNER"
mkdir -p "$ROOT/releases" "$ROOT/static" "$ROOT/media" "$ROOT/data" "$ROOT/backups" "$ACME"
touch "$ROOT/.verstak"
chown root:root "$ROOT" "$ROOT/releases"
chown "$OWNER:" "$ROOT/static" "$ROOT/media" "$ROOT/data"
chmod 755 "$ROOT" "$ROOT/static" "$ROOT/media" "$ACME"
chmod 750 "$ROOT/data"
chmod 700 "$ROOT/backups"

random() { head -c "$1" /dev/urandom | od -An -tx1 | tr -d ' \n'; }
get() { sed -n "s/^$1=//p" "$ENV" | head -n1; }
put() {
    local tmp
    tmp=$(mktemp "$ROOT/.env.XXXXXX")
    grep -v "^$1=" "$ENV" >"$tmp" || true
    printf '%s=%s\n' "$1" "$2" >>"$tmp"
    chown "root:$OWNER" "$tmp"
    chmod 640 "$tmp"
    mv "$tmp" "$ENV"
}
if [ ! -f "$ENV" ]; then
    (umask 077; printf '# %s\n' "$(t 'Секреты и настройки сайта. После правки: systemctl restart' 'The site: secrets and settings. After a change: systemctl restart') $UNIT" >"$ENV")
    put SECRET_KEY "$(random 40)"
fi
put ALLOWED_HOSTS "${HOSTS// /,}"
put SITE_DATA "$ROOT/data"
put SITE_STATIC "$ROOT/static"
put SITE_MEDIA "$ROOT/media"
if [ -z "$(get HTTPS)" ]; then put HTTPS 0; fi

if [ -z "$(get APP_PORT)" ]; then
    p=8100
    while (exec 3<>"/dev/tcp/127.0.0.1/$p") 2>/dev/null; do p=$((p + 1)); done
    put APP_PORT "$p"
fi
APP_PORT=$(get APP_PORT)

# ---- the database

DBN=${NAME//-/_}
if [ "$DB" != sqlite ] && [ "$DB_HERE" = 1 ]; then
    say "$(t 'База данных' 'Database')"
    if [ -z "$(get DB_PASSWORD)" ]; then put DB_PASSWORD "$(random 20)"; fi
    pw=$(get DB_PASSWORD)
    put DB_NAME "$DBN"
    put DB_USER "$DBN"
    if [ "$DB" = postgresql ]; then
        if have dnf && [ ! -f /var/lib/pgsql/data/PG_VERSION ]; then postgresql-setup --initdb; fi
        if have pacman && [ ! -f /var/lib/postgres/data/PG_VERSION ]; then runuser -u postgres -- initdb --locale=C.UTF-8 --encoding=UTF8 -D /var/lib/postgres/data >/dev/null; fi
        systemctl enable --now postgresql
        # (By the socket and the system's user names: no password in the way,
        # whatever pg_hba.conf says of the network.)
        sock=$(cd / && runuser -u postgres -- psql -Atc 'show unix_socket_directories' | cut -d, -f1)
        put DB_HOST "$sock"
        put DB_PORT "$(cd / && runuser -u postgres -- psql -Atc 'show port')"
        put DB_USER "$OWNER"
        (
            cd /
            q() { runuser -u postgres -- psql -v ON_ERROR_STOP=1 -Atqc "$1"; }
            [ -n "$(q "select 1 from pg_roles where rolname = '$OWNER'")" ] || q "create role \"$OWNER\" login"
            q "alter role \"$OWNER\" password '$pw'"
            [ -n "$(q "select 1 from pg_database where datname = '$DBN'")" ] || q "create database \"$DBN\" owner \"$OWNER\""
        )
    else
        if have pacman && [ ! -d /var/lib/mysql/mysql ]; then mariadb-install-db --user=mysql --basedir=/usr --datadir=/var/lib/mysql >/dev/null; fi
        systemctl enable --now mariadb 2>/dev/null || systemctl enable --now mysql
        put DB_HOST 127.0.0.1
        put DB_PORT 3306
        sql=$(command -v mariadb || command -v mysql)
        "$sql" -e "create database if not exists \`$DBN\` character set utf8mb4; create user if not exists '$DBN'@'127.0.0.1' identified by '$pw'; create user if not exists '$DBN'@'localhost' identified by '$pw'; alter user '$DBN'@'127.0.0.1' identified by '$pw'; alter user '$DBN'@'localhost' identified by '$pw'; grant all on \`$DBN\`.* to '$DBN'@'127.0.0.1'; grant all on \`$DBN\`.* to '$DBN'@'localhost'"
    fi
elif [ "$DB" != sqlite ] && [ -z "$(get DB_USER)" ]; then
    for k in NAME HOST PORT; do
        v=DB_DEFAULT_$k
        if [ -z "$(get "DB_$k")" ]; then put "DB_$k" "${!v}"; fi
    done
    put DB_USER ''
    put DB_PASSWORD ''
    die "$(t "Впишите доступ к базе (DB_HOST, DB_NAME, DB_USER, DB_PASSWORD) в $ENV и запустите install.sh ещё раз." "Write the database's access (DB_HOST, DB_NAME, DB_USER, DB_PASSWORD) into $ENV and run install.sh again.")"
fi

# ---- the new version, beside the one that works

say "$(t 'Сайт и его пакеты' 'The site and its packages')"
READY=0
undo() {
    if [ "$READY" = 0 ]; then
        rm -rf "$NEW"
        [ "$FIRST" = 1 ] || warn "$(t 'Обновление не удалось, работает прежняя версия.' 'The update failed, the old version is at work.')"
    fi
}
trap undo EXIT
mkdir -p "$NEW/app"
tar xzf app.tar.gz -C "$NEW/app" --no-same-owner
cp requirements.txt "$NEW/"
export UV_PYTHON_INSTALL_DIR=$ROOT/python UV_CACHE_DIR=$ROOT/.cache UV_NO_PROGRESS=1
UV=$(command -v uv || echo "$ROOT/bin/uv")
if [ ! -x "$UV" ]; then
    curl -LsSf https://astral.sh/uv/install.sh -o "$NEW/uv.sh"
    env UV_INSTALL_DIR="$ROOT/bin" UV_NO_MODIFY_PATH=1 sh "$NEW/uv.sh" >/dev/null 2>&1 || die "uv: $(t 'не установился, нужен интернет' 'not installed, the network is needed')"
    rm "$NEW/uv.sh"
fi
"$UV" venv -q --managed-python --python "$PYTHON" "$NEW/venv" || "$UV" venv -q --python "$PYTHON" "$NEW/venv"
"$UV" pip install -q --python "$NEW/venv/bin/python" -r "$NEW/requirements.txt"
"$NEW/venv/bin/python" -m compileall -q "$NEW/app" || true
chmod -R a+rX "$NEW"
if have selinuxenabled && selinuxenabled; then
    chcon -R -t bin_t "$NEW/venv/bin" "$ROOT/python" 2>/dev/null || true
    chcon -R -t httpd_sys_content_t "$ROOT/static" "$ROOT/media" "$ACME" || true
    setsebool -P httpd_can_network_connect 1 || true
fi

dj() { (cd "$NEW/app" && runuser -u "$OWNER" -- env DJANGO_SETTINGS_MODULE=release_settings "SITE_ENV=$ENV" "$NEW/venv/bin/python" manage.py "$@"); }

if [ -d seed ] && [ ! -e "$ROOT/data/.seeded" ] && [ "$FIRST" = 1 ]; then
    if [ -d seed/data ]; then cp -rn seed/data/. "$ROOT/data/"; fi
    if [ -d seed/media ]; then cp -rn seed/media/. "$ROOT/media/"; fi
    touch "$ROOT/data/.seeded"
    chown -R "$OWNER:" "$ROOT/data" "$ROOT/media"
fi

if [ "$FIRST" = 0 ]; then
    say "$(t 'Копия базы' 'A copy of the database') → $ROOT/backups"
    b=$ROOT/backups/$(basename "$NEW")
    case "$DB:$DB_HERE" in
        sqlite:*)
            for f in "$ROOT"/data/*; do
                [ -f "$f" ] && head -c 15 "$f" | grep -q 'SQLite format 3' || continue
                "$NEW/venv/bin/python" -c 'import sqlite3, sys; a = sqlite3.connect(sys.argv[1]); b = sqlite3.connect(sys.argv[2]); a.backup(b); b.close()' "$f" "$b-$(basename "$f")"
            done ;;
        postgresql:1) (cd / && runuser -u postgres -- pg_dump "$DBN") | gzip >"$b.sql.gz" ;;
        mysql:1) "$(command -v mariadb-dump || command -v mysqldump)" "$DBN" | gzip >"$b.sql.gz" ;;
        *) warn "$(t 'База на другом сервере: копию сделайте сами.' 'The database is on another server: copy it yourself.')" ;;
    esac
    # shellcheck disable=SC2012
    ls -1t "$ROOT"/backups/* 2>/dev/null | tail -n +11 | xargs -r rm -f --
fi

say "$(t 'Таблицы и статика' 'Tables and static files')"
dj migrate --noinput
dj collectstatic --noinput | tail -n1

# ---- the service

say "$(t 'Служба' 'Service') $UNIT"
workers=$(($(nproc) * 2 + 1))
if [ "$workers" -gt 9 ]; then workers=9; fi
cat >"/etc/systemd/system/$UNIT.service" <<UNITEND
[Unit]
Description=$MAIN (gunicorn)
After=network.target postgresql.service mariadb.service

[Service]
User=$OWNER
Group=$OWNER
WorkingDirectory=$ROOT/current/app
Environment=DJANGO_SETTINGS_MODULE=release_settings SITE_ENV=$ENV
ExecStart=$ROOT/current/venv/bin/python -m gunicorn $WSGI --bind 127.0.0.1:$APP_PORT --workers $workers --access-logfile -
ExecReload=/bin/kill -s HUP \$MAINPID
Restart=on-failure
RestartSec=3
PrivateTmp=true
NoNewPrivileges=true
ProtectSystem=full
ProtectHome=true

[Install]
WantedBy=multi-user.target
UNITEND
cat >"$ROOT/manage" <<MANAGEEND
#!/bin/sh
# manage.py of the site: sudo $ROOT/manage createsuperuser
cd "$ROOT/current/app" && exec runuser -u $OWNER -- env DJANGO_SETTINGS_MODULE=release_settings SITE_ENV=$ENV "$ROOT/current/venv/bin/python" manage.py "\$@"
MANAGEEND
chmod 755 "$ROOT/manage"

old=$(readlink "$ROOT/current" 2>/dev/null || true)
point() { ln -s "$1" "$ROOT/.next" && mv -T "$ROOT/.next" "$ROOT/current"; }
rm -f "$ROOT/.next"
answers() { # port
    local i code
    for i in $(seq 40); do
        code=$(curl -s -o /dev/null -m 5 -w '%{http_code}' -H "Host: $MAIN" "http://127.0.0.1:$1/" || true)
        case "$code" in 000 | 502 | 503) sleep 0.5 ;; *) echo "$code"; return ;; esac
    done
    echo 000
}
point "$NEW"
systemctl daemon-reload
systemctl enable -q "$UNIT"
systemctl restart "$UNIT"
code=$(answers "$APP_PORT")
case "$code" in 000 | 5*)
    journalctl -u "$UNIT" -n 40 --no-pager >&2 || true
    if [ -n "$old" ]; then point "$old"; systemctl restart "$UNIT"; answers "$APP_PORT" >/dev/null; else rm -f "$ROOT/current"; systemctl disable -q --now "$UNIT"; fi
    die "$(t 'Сайт не отвечает, код' 'The site does not answer, code') $code. $(t 'Причина выше.' 'The reason is above.')" ;;
esac
READY=1
# shellcheck disable=SC2012
ls -1d "$ROOT"/releases/* | sort -r | tail -n +4 | xargs -r rm -rf --

# ---- the web server

say "$WEB"
if [ "$WEB" = nginx ]; then
    CONF=/etc/nginx/conf.d/$UNIT.conf
    mkdir -p /etc/nginx/conf.d
    if ! grep -qE '^\s*include\s+(/etc/nginx/)?conf\.d/\*\.conf' /etc/nginx/nginx.conf; then
        cp -n /etc/nginx/nginx.conf /etc/nginx/nginx.conf.before-verstak
        sed -i '0,/^\s*http\s*{/s//http {\n    include \/etc\/nginx\/conf.d\/*.conf;/' /etc/nginx/nginx.conf
    fi
    check() { nginx -t; }
    HOW=/etc/nginx
elif [ -d /etc/apache2/sites-available ]; then
    CONF=/etc/apache2/sites-available/$UNIT.conf
    a2enmod -q proxy proxy_http headers alias >/dev/null
    if [ "$HTTPS" = 1 ]; then a2enmod -q ssl >/dev/null; fi
    check() { a2ensite -q "$UNIT" >/dev/null && apache2ctl configtest; }
    HOW=/etc/apache2
else
    CONF=/etc/httpd/conf.d/$UNIT.conf
    mkdir -p /etc/httpd/conf.d
    main=/etc/httpd/conf/httpd.conf
    if have pacman; then
        cp -n $main $main.before-verstak
        for m in proxy proxy_http headers alias ssl socache_shmcb; do
            sed -i "s|^#\(LoadModule ${m}_module \)|\1|" $main
        done
        grep -qE '^\s*Include(Optional)?\s+conf\.d/\*\.conf' $main || printf '\nIncludeOptional conf.d/*.conf\n' >>$main
    fi
    # (Fedora's ssl.conf wants a certificate made at Apache's first start.)
    if [ -f /etc/httpd/conf.d/ssl.conf ] && [ ! -s /etc/pki/tls/certs/localhost.crt ]; then systemctl start httpd-init 2>/dev/null || true; fi
    check() { httpd -t; }
    HOW=/etc/httpd
fi

render() { # http | https
    local text aliases='' listen='' p
    text=$(cat "web/$WEB-$1.conf")
    for h in $HOSTS; do
        if [ "$h" != "$MAIN" ]; then aliases+="    ServerAlias $h"$'\n'; fi
    done
    for p in $([ "$1" = https ] && echo 80 443 || echo "$PORT"); do
        grep -rqE "^\s*Listen\s+(\S+:)?$p\b" --exclude="$UNIT.conf" "$HOW" 2>/dev/null || listen+="Listen $p"$'\n'
    done
    text=${text//@BODY@/$(cat "web/$WEB-body.conf")}
    text=${text//@LISTEN@/${listen%$'\n'}}
    text=${text//@ALIASES@/${aliases%$'\n'}}
    text=${text//@HOSTS@/$HOSTS}
    text=${text//@MAIN@/$MAIN}
    text=${text//@PORT@/$PORT}
    text=${text//@APP@/127.0.0.1:$APP_PORT}
    text=${text//@STATIC_URL@/$STATIC_URL}
    text=${text//@MEDIA_URL@/$MEDIA_URL}
    text=${text//@STATIC@/$ROOT/static}
    text=${text//@MEDIA@/$ROOT/media}
    text=${text//@ACME@/$ACME}
    text=${text//@CERT@/$CERT}
    # (Without IPv6 nginx doesn't start on such an address.)
    if [ ! -e /proc/net/if_inet6 ]; then text=$(sed '/listen \[::\]/d' <<<"$text"); fi
    if [ -f "$CONF" ]; then cp "$CONF" "$ROOT/web.before"; else rm -f "$ROOT/web.before"; fi
    printf '%s\n' "$text" >"$CONF"
    if ! check 2>"$ROOT/web.log"; then
        cat "$ROOT/web.log" >&2
        if [ -f "$ROOT/web.before" ]; then cp "$ROOT/web.before" "$CONF"; else rm -f "$CONF" "/etc/apache2/sites-enabled/$UNIT.conf"; fi
        die "$WEB: $(t 'не принял настройки, они возвращены как были' 'refused the settings, they are back as they were')"
    fi
    systemctl enable -q "$WEB_UNIT"
    systemctl reload-or-restart "$WEB_UNIT"
}

if [ "$HTTPS" = 1 ] && [ -f "$CERT/fullchain.pem" ]; then render https; else render http; fi

if have firewall-cmd && firewall-cmd --state >/dev/null 2>&1; then
    for p in $PORT $([ "$HTTPS" = 0 ] || echo 443); do firewall-cmd -q --add-port="$p/tcp"; firewall-cmd -q --permanent --add-port="$p/tcp"; done
elif have ufw && ufw status 2>/dev/null | grep -q '^Status: active'; then
    for p in $PORT $([ "$HTTPS" = 0 ] || echo 443); do ufw allow "$p/tcp" >/dev/null; done
fi

if [ "$HTTPS" = 1 ] && [ ! -f "$CERT/fullchain.pem" ]; then
    say "$(t 'Сертификат' 'Certificate') Let's Encrypt"
    have certbot || pkg certbot
    names=()
    for h in $HOSTS; do names+=(-d "$h"); done
    mail=(--register-unsafely-without-email)
    if [ -n "$EMAIL" ]; then mail=(-m "$EMAIL"); fi
    if certbot certonly -n --agree-tos --webroot -w "$ACME" --cert-name "$MAIN" "${names[@]}" "${mail[@]}" --deploy-hook "systemctl reload $WEB_UNIT"; then
        render https
        systemctl enable -q --now certbot.timer 2>/dev/null || systemctl enable -q --now certbot-renew.timer 2>/dev/null || warn "$(t 'Продлевайте сертификат сами:' 'Renew the certificate yourself:') certbot renew"
    else
        warn "$(t 'Сертификат не получен: имя должно указывать на этот сервер, порт 80 — быть открыт снаружи. Сайт пока работает по HTTP; исправьте и запустите install.sh ещё раз.' 'No certificate: the name must point at this server and port 80 be open from outside. The site works by HTTP for now; put it right and run install.sh again.')"
    fi
fi
secure=$([ "$HTTPS" = 1 ] && [ -f "$CERT/fullchain.pem" ] && echo 1 || echo 0)
if [ "$(get HTTPS)" != "$secure" ]; then
    put HTTPS "$secure"
    systemctl restart "$UNIT"
    answers "$APP_PORT" >/dev/null
fi

# ---- the end

code=$(answers "$PORT")
url=http://$MAIN
if [ "$PORT" != 80 ]; then url+=":$PORT"; fi
if [ "$secure" = 1 ]; then url=https://$MAIN; fi
case "$code" in 000 | 5*) die "$WEB → $(t 'сайт: нет ответа, код' 'site: no answer, code') $code. journalctl -u $UNIT -u $WEB_UNIT" ;; esac
say "$(t 'Готово:' 'Done:') $url ($code)"
echo "$(t 'Администратор:' 'Administrator:')  sudo $ROOT/manage createsuperuser"
echo "$(t 'Журнал:' 'Log:')  journalctl -u $UNIT -f"
echo "$(t 'Настройки:' 'Settings:')  $ENV"
if [ "$FIRST" = 1 ] && [ -t 0 ] && [ ! -d seed/data ]; then
    read -r -p "$(t 'Создать администратора сейчас? [Y/n] ' 'Make an administrator now? [Y/n] ')" yes
    case "$yes" in [nNнН]*) ;; *) "$ROOT/manage" createsuperuser || true ;; esac
fi
