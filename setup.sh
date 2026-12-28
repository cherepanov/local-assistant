#!/usr/bin/env bash
# Start the selected model, then bring up the stack.
# Usage: ./setup.sh [modelname-or-hf-link]
# MODEL_START replaces the Arc launcher. LLAMA_API_KEY_FILE is sent to llama-server.
set -Eeuo pipefail

cd "$(dirname "$0")"
ARC_REPO="${ARC_REPO:-https://github.com/cherepanov/dotfiles.git}"
ARC_REF="${ARC_REF:-master}"
STATE="$PWD/.state"
ARC="$STATE/dotfiles/inference/arc"
LOG="$STATE/setup.log"
MODEL_LOG="$STATE/model.log"
mkdir -p "$STATE"

DEFAULT_MODEL=qwen2.5-coder-7b-instruct-q4_k_m
[[ -z "${MODEL_START:-}" ]] || DEFAULT_MODEL=""
MODEL="${1:-$(cat "$STATE/model" 2>/dev/null || echo "$DEFAULT_MODEL")}"
[[ -n "$MODEL" ]] || { echo "Usage: MODEL_START=SCRIPT $0 MODEL" >&2; exit 1; }

API_KEY=""
if [[ -n "${LLAMA_API_KEY_FILE:-}" ]]; then
    [[ -r "$LLAMA_API_KEY_FILE" ]] || { echo "Cannot read LLAMA_API_KEY_FILE: $LLAMA_API_KEY_FILE" >&2; exit 1; }
    API_KEY="$(tr -d '\n' <"$LLAMA_API_KEY_FILE")"
fi
export LLAMA_API_KEY="$API_KEY"

exec 3>&2 >"$LOG" 2>&1 </dev/null
trap 'echo "setup failed; see $LOG" >&3; tail -n 20 "$LOG" >&3' ERR
export GIT_TERMINAL_PROMPT=0

# --- model launcher ---
if [[ -n "${MODEL_START:-}" ]]; then
    [[ -x "$MODEL_START" ]] || { echo "MODEL_START is not executable: $MODEL_START"; false; }
else
    if [[ -d "$STATE/dotfiles/.git" ]]; then
        git -C "$STATE/dotfiles" remote set-url origin "$ARC_REPO"
        git -C "$STATE/dotfiles" fetch -q --depth 1 origin "$ARC_REF"
        git -C "$STATE/dotfiles" checkout -q --detach FETCH_HEAD
    else
        git clone -q --depth 1 --filter=blob:none --sparse --branch "$ARC_REF" "$ARC_REPO" "$STATE/dotfiles"
        git -C "$STATE/dotfiles" sparse-checkout set inference/arc
    fi
    MODEL_START="$ARC/start-model.sh"
fi
grep -q -- --non-interactive "$MODEL_START" || {
    echo "$MODEL_START has no --non-interactive"
    false
}

# --- Model ---
served_model() {
    local auth=()
    [[ -z "$API_KEY" ]] || auth=(-H "Authorization: Bearer $API_KEY")
    curl -fsS -m 2 "${auth[@]}" http://127.0.0.1:8080/v1/models 2>/dev/null \
        | python3 -c 'import json,sys; print(json.load(sys.stdin)["data"][0]["id"])' 2>/dev/null || true
}

# Drop a leftover Compose llama service before the host launcher takes port 8080.
docker compose up -d --no-start --remove-orphans

previous="$(cat "$STATE/model" 2>/dev/null || true)"
if [[ -n "$(served_model)" && -n "$previous" && "$MODEL" != "$previous" && -f "$STATE/model.pid" ]]; then
    kill "$(cat "$STATE/model.pid")" 2>/dev/null || true
    for _ in $(seq 1 30); do [[ -z "$(served_model)" ]] && break; sleep 1; done
fi

if [[ -z "$(served_model)" ]]; then
    setsid "$MODEL_START" --non-interactive "$MODEL" >"$MODEL_LOG" 2>&1 3>&- &
    pid=$!
    echo "$pid" >"$STATE/model.pid"
    until curl -fsS -m 2 -o /dev/null http://127.0.0.1:8080/health 2>/dev/null; do
        if ! kill -0 "$pid" 2>/dev/null; then
            # A launcher for a service exits once the server is up.
            wait "$pid" && curl -fsS -m 2 -o /dev/null http://127.0.0.1:8080/health && break
            cat "$MODEL_LOG"
            false
        fi
        sleep 2
    done
elif [[ "$MODEL" != "$previous" ]]; then
    # Succeeds only when the running server already serves this model.
    "$MODEL_START" --non-interactive "$MODEL"
fi
echo "$MODEL" >"$STATE/model"

# --- Open WebUI, speech-to-text, text-to-speech ---
# Include every address on this host. The default route may be a VPN, not the LAN.
hosts="localhost, 127.0.0.1, $(hostname -s)"
default_sni=""
while read -r addr; do
    hosts+=", $addr"
    # Prefer the LAN address. A VPN address is usually not how browsers open the UI.
    if [[ -z "$default_sni" || "$addr" == 192.168.* ]]; then
        default_sni="$addr"
    fi
done < <(ip -4 -o addr show scope global | awk '$2 !~ /^(docker|br-|veth|cni|flannel|virbr)/ { sub(/\/.*/, "", $4); print $4 }')
export OPEN_WEBUI_HTTPS_HOSTS="$hosts"
export OPEN_WEBUI_DEFAULT_SNI="${default_sni:-localhost}"
docker compose up -d --build --remove-orphans --wait --wait-timeout 300
