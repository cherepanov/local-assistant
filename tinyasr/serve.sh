#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
image="${IMAGE:-tinyasr}"
name="${TINYASR_STT_NAME:-tinyasr-stt}"
port="${TINYASR_PORT:-8090}"

docker build --network=host -t "$image" "$here"

if docker ps -a --format '{{.Names}}' | grep -qx "$name"; then
  docker rm -f "$name" >/dev/null
fi

docker run -d \
  --name "$name" \
  --restart unless-stopped \
  --init \
  --network host \
  -e "TINYASR_BIND=0.0.0.0:${port}" \
  ${TINYASR_LANG:+-e "TINYASR_LANG=${TINYASR_LANG}"} \
  ${TINYASR_THREADS:+-e "TINYASR_THREADS=${TINYASR_THREADS}"} \
  "$image" --serve >/dev/null

for _ in $(seq 1 50); do
  if curl -fsS -m 1 "http://127.0.0.1:${port}/health" >/dev/null 2>&1; then
    echo "TinyASR STT: http://127.0.0.1:${port}/v1/audio/transcriptions"
    exit 0
  fi
  sleep 0.2
done

echo "TinyASR STT did not become ready on port ${port}" >&2
docker logs "$name" >&2 || true
exit 1
