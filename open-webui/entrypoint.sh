#!/usr/bin/env bash
# Apply the local stack's saved config, then run Open WebUI.
set -euo pipefail

apply_config() {
    python3 /opt/arc/config.py \
        "$ARC_PROVIDER_URL" "$ARC_STT_URL" /opt/arc/weather.py "$ARC_TTS_URL"
}

if [[ -f /app/backend/data/webui.db ]]; then
    apply_config
    exec bash start.sh
fi

# A fresh volume has no tables yet, so create them with a first start.
bash start.sh &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
until curl -fsS -o /dev/null "http://127.0.0.1:${PORT:-8080}/health"; do
    kill -0 "$pid"
    sleep 1
done
apply_config
kill "$pid"
wait "$pid" || true
trap - EXIT
exec bash start.sh
