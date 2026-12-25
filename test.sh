#!/usr/bin/env bash
# Every test, the windows' ones each in a process of its own, at the same time.
# With --real also those that need the network.
cd "$(dirname "$0")" || exit 1
bin=$(cargo test --no-run --message-format=json 2>/dev/null | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -1)
[ -n "$bin" ] || { cargo test --no-run; exit 1; }
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
"$bin" --skip ui_tests > "$out/unit" 2>&1 &
"$bin" --list 2>/dev/null | sed -n 's/^\(ui_tests::.*\): test$/\1/p' | while read -r t; do
    case $t in *::real_*) [ "$1" = --real ] || continue ;; esac
    echo "$t"
done | xargs -P "$(( ($(nproc) + 1) / 2 ))" -I{} sh -c '"$1" --exact "$2" --include-ignored > "$3/$2" 2>&1 || true' _ "$bin" {} "$out"
wait
grep -h '^test result' "$out"/* | awk '{p += $4; f += $6; i += $8} END {print "passed " p ", failed " f ", ignored " i}'
bad=$(grep -L '^test result: ok' "$out"/*)
[ -z "$bad" ] || { for b in $bad; do echo "--- ${b##*/}"; tail -40 "$b"; done; exit 1; }
