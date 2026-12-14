#!/usr/bin/env bash
# Proof against a REAL calrs with an empty database: apply, apply again (no change), change one value, apply (one change), and read the pages back.
#   tests/real.sh CALRS_BINARY CALB_BINARY DECLARATION_JSON
# Needs sqlite3 and curl, and CALRS_SRC = a calrs source tree (the server reads its templates/ from the working directory). Runs calrs on 127.0.0.1:3917 for the page check; leaves nothing outside its temporary directory.
set -euo pipefail
calrs=$1 calb=$2 decl=$3
work=$(mktemp -d); trap 'kill "${serverpid:-0}" 2>/dev/null || true; rm -f "$work"/*; rmdir "$work" 2>/dev/null || true' EXIT
printf '%s\n' 'https://studio.example/room' > "$work/url"
printf '%s\n' 'Example small print.' > "$work/fine"
args=(--db "$work/calrs.db" --declaration "$decl" --set-file "RIVERSIDE_STUDIO_URL=$work/url" --set-file "FINE_PRINT=$work/fine")
printf 'testpass-123456\n' | "$calrs" --data-dir "$work" user create --email host@example.test --name Host --password-stdin >/dev/null 2>&1
echo "== username: $(sqlite3 "$work/calrs.db" 'select username from users')"
echo "== check on the empty database (exit 3 = drift)"; set +e; "$calb" check "${args[@]}" | tail -3; echo "rc=${PIPESTATUS[0]}"; set -e
echo "== apply"; "$calb" apply "${args[@]}" | grep -c '^changed:'
echo "== apply again"; "$calb" apply "${args[@]}"
echo "== check again"; "$calb" check "${args[@]}"
echo "== change one value in the database (the host edits a title by hand), then apply"
sqlite3 "$work/calrs.db" "update event_types set title='Coffee' where slug='coffee'"
"$calb" apply "${args[@]}"
echo "== types"; sqlite3 -header "$work/calrs.db" "select slug, duration_min d, buffer_before b, min_notice_min n, visibility v, requires_confirmation c, section from event_types order by coalesce(page_position,9999)"
echo "== pages"
(cd "${CALRS_SRC:?set CALRS_SRC to a calrs source tree}" && CALRS_BASE_URL=http://127.0.0.1:3917 exec "$calrs" --data-dir "$work" serve --port 3917 >"$work/serve.log" 2>&1) & serverpid=$!
for i in 1 2 3 4 5 6 7 8 9 10; do curl -s -o /dev/null http://127.0.0.1:3917/ && break; read -t 1 _ </dev/null || true; done
u=$(sqlite3 "$work/calrs.db" 'select username from users')
curl -s "http://127.0.0.1:3917/u/$u" | { grep -o 'href="/u/[^"]*"' || true; } | sort -u
echo "-- default page of coffee:"; curl -s "http://127.0.0.1:3917/u/$u/coffee" | grep -A3 'class="subtitle"' | sed 's/^ *//' | head -8
echo "-- private type on the public page (must be 0): $(curl -s "http://127.0.0.1:3917/u/$u" | { grep -c 'private-session' || true; })"
