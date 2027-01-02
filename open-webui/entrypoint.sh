#!/usr/bin/env bash
# Apply the local stack's saved config, then run Open WebUI.
set -euo pipefail

apply_config() {
    python3 /opt/arc/config.py \
        "$ARC_PROVIDER_URL" "$ARC_STT_URL" /opt/arc/weather.py "$ARC_TTS_URL"
}

run_ui() {
    python3 /opt/arc/seed_guest.py /opt/arc/guest.toml &
    seed_pid=$!
    bash start.sh &
    ui_pid=$!
    trap 'kill "$ui_pid" "$seed_pid" 2>/dev/null || true' TERM INT
    wait "$ui_pid"
}

if [[ -f /app/backend/data/webui.db ]]; then
    apply_config
    run_ui
    exit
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
run_ui
