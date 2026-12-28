#!/bin/sh
set -eu
image="dn7-distribution:test-$$"
docker build -t "$image" .
volume=$(docker volume create)
server=""
cleanup() {
  if [ -n "$server" ]; then docker rm -f "$server" >/dev/null; fi
  docker volume rm "$volume" >/dev/null
}
trap cleanup EXIT
openssl rand -hex 24 | docker run --rm -i -v "$volume:/data" "$image" init --config /etc/dn7/site.toml
server=$(docker run -d -p 127.0.0.1::8080 -v "$volume:/data" "$image")
address=$(docker port "$server" 8080/tcp)
test "$(curl -fsS --retry 6 --retry-connrefused "http://$address/healthz")" = ok
curl -fsS "http://$address/" | grep -q /assets/download.css
docker stop "$server" >/dev/null
test "$(docker inspect -f '{{.State.ExitCode}}' "$server")" = 0
