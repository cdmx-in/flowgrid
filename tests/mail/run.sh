#!/usr/bin/env bash
# The mail sender against a real Postfix: STARTTLS, implicit TLS, sign-in, a private certificate
# authority, and delivery to a mailbox. Starts one container on the default bridge, published on
# loopback, and removes it.
#
#   tests/mail/run.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
image=${MAIL_IMAGE:-debian:12@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6}
name=flowgrid-mail-test-$$
work=$(mktemp -d)
finish() {
  local rc=$?
  [ "$rc" = 0 ] || docker logs "$name" 2>&1 | tail -30
  docker rm -f "$name" >/dev/null 2>&1
  rm -rf "$work"
  exit "$rc"
}
trap finish EXIT

password=$(openssl rand -hex 16)
docker run -d --name "$name" -p 127.0.0.1::587 -p 127.0.0.1::465 -e PASSWORD="$password" \
  -v "$PWD/tests/mail/postfix.sh:/postfix.sh:ro" "$image" sh /postfix.sh >/dev/null
starttls=$(docker port "$name" 587/tcp | sed 's/.*://')
implicit=$(docker port "$name" 465/tcp | sed 's/.*://')

ready=
for _ in $(seq 120); do
  if docker cp "$name:/certs/ca.pem" "$work/ca.pem" >/dev/null 2>&1 &&
    openssl s_client -connect "127.0.0.1:$implicit" -CAfile "$work/ca.pem" -verify_return_error </dev/null >/dev/null 2>&1; then
    ready=yes
    break
  fi
  sleep 2
done
[ -n "$ready" ] || { echo "Postfix did not come up"; exit 1; }

FLOWGRID_REAL_SMTP_CA=$work/ca.pem FLOWGRID_REAL_SMTP_STARTTLS=$starttls FLOWGRID_REAL_SMTP_TLS=$implicit \
  FLOWGRID_REAL_SMTP_PASSWORD=$password \
  cargo test --locked --bin flowgrid real_mail -- --ignored --nocapture

# Accepted is not delivered: both messages, and no other, must be in the mailbox.
for _ in $(seq 30); do
  mailbox=$(docker exec "$name" cat /var/mail/dev 2>/dev/null || true)
  [ "$(grep -ci '^message-id:' <<<"$mailbox" || true)" -ge 2 ] && break
  sleep 1
done
[ "$(grep -ci '^message-id:' <<<"$mailbox")" = 2 ]
grep -q 'flowgrid-test-1-' <<<"$mailbox"
grep -q 'flowgrid-test-2-' <<<"$mailbox"
echo "both messages were delivered"
