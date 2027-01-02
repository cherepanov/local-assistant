#!/usr/bin/env bash
# Start Open WebUI in Docker, already pointed at start-model.sh's llama-server.
set -Eeuo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

die() {
    echo "ERROR: $*" >&2
    exit 1
}

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}

usage() {
    echo "Usage: $0 [--port PORT] [--model-port PORT]" >&2
    exit 1
}

UI_PORT=3000
MODEL_PORT=8080
NAME="${OPEN_WEBUI_NAME:-open-webui}"
IMAGE="${OPEN_WEBUI_IMAGE:-ghcr.io/open-webui/open-webui:main}"
VOLUME="${OPEN_WEBUI_VOLUME:-open-webui}"
PROVIDER_URL=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --port)
            [[ $# -ge 2 ]] || usage
            UI_PORT="$2"
            shift 2
            ;;
        --port=*)
            UI_PORT="${1#--port=}"
            shift
            ;;
        --model-port)
            [[ $# -ge 2 ]] || usage
            MODEL_PORT="$2"
            shift 2
            ;;
        --model-port=*)
            MODEL_PORT="${1#--model-port=}"
            shift
            ;;
        -h|--help)
            usage
            ;;
        *)
            usage
            ;;
    esac
done

[[ "$UI_PORT" =~ ^[0-9]+$ ]] && (( UI_PORT >= 1 && UI_PORT <= 65535 )) || die "invalid port: $UI_PORT"
[[ "$MODEL_PORT" =~ ^[0-9]+$ ]] && (( MODEL_PORT >= 1 && MODEL_PORT <= 65535 )) || die "invalid model port: $MODEL_PORT"

need_cmd docker
need_cmd curl
docker info >/dev/null 2>&1 || die "Docker is not available."

PROVIDER_URL="http://host.docker.internal:${MODEL_PORT}/v1"
API_KEY=""
if [[ -n "${LLAMA_API_KEY_FILE:-}" ]]; then
    [[ -r "$LLAMA_API_KEY_FILE" ]] || die "Cannot read LLAMA_API_KEY_FILE: $LLAMA_API_KEY_FILE"
    API_KEY="$(tr -d '\n' <"$LLAMA_API_KEY_FILE")"
fi
TINYASR_DIR="${TINYASR_DIR:-$SCRIPT_DIR/tinyasr}"
TINYASR_PORT="${TINYASR_PORT:-8090}"
STT_URL="http://host.docker.internal:${TINYASR_PORT}/v1"

# The data volume is also named open-webui. Untyped docker inspect prefers
# that volume once the container is gone, and volume JSON has no HostConfig.
inspect_container() {
    docker inspect --type container "$@"
}

container_exists() {
    inspect_container "$NAME" >/dev/null 2>&1
}

container_running() {
    [[ "$(inspect_container -f '{{.State.Running}}' "$NAME" 2>/dev/null || true)" == "true" ]]
}

published_ui_port() {
    inspect_container -f '{{(index (index .NetworkSettings.Ports "8080/tcp") 0).HostPort}}' "$NAME"
}

wait_http() {
    local url="$1"
    local tries="${2:-60}"
    local i
    for ((i = 1; i <= tries; i++)); do
        if curl -fsS -m 2 -o /dev/null "$url" 2>/dev/null; then
            return 0
        fi
        sleep 1
    done
    return 1
}

ensure_image() {
    docker image inspect "$IMAGE" >/dev/null 2>&1 || docker pull "$IMAGE"
}

create_container() {
    if ss -ltn sport = :"$UI_PORT" | grep -q ":$UI_PORT"; then
        die "port $UI_PORT is already in use."
    fi
    ensure_image
    docker volume create "$VOLUME" >/dev/null
    docker run -d \
        --name "$NAME" \
        --restart always \
        -p "${UI_PORT}:8080" \
        --add-host=host.docker.internal:host-gateway \
        -v "${VOLUME}:/app/backend/data" \
        -e ENABLE_OPENAI_API=True \
        -e "OPENAI_API_BASE_URLS=${PROVIDER_URL}" \
        -e OPENAI_API_KEYS= \
        -e "OPENAI_API_CONFIGS={\"0\":{\"enable\":true,\"auth_type\":\"none\",\"provider\":\"llama.cpp\",\"connection_type\":\"local\",\"api_type\":\"chat_completions\"}}" \
        -e AIOHTTP_CLIENT_TIMEOUT_MODEL_LIST=30 \
        -e BYPASS_MODEL_ACCESS_CONTROL=true \
        -e ENABLE_TOOL_SEARCH=True \
        -e ENABLE_WEB_SEARCH=True \
        -e WEB_SEARCH_ENGINE=duckduckgo \
        -e 'DEFAULT_MODEL_METADATA={"capabilities":{"web_search":true},"defaultFeatureIds":["web_search"]}' \
        -e 'DEFAULT_MODEL_PARAMS={"function_calling":"legacy"}' \
        "$IMAGE" >/dev/null
}

ensure_lingua() {
    if docker exec "$NAME" python3 -c 'import lingua' >/dev/null 2>&1; then
        return 0
    fi
    docker exec "$NAME" python3 -m pip install --disable-pip-version-check lingua-language-detector
}

# Persistent Open WebUI config ignores later env changes, so write the
# llama.cpp connection, Tool Search, web search, TinyASR STT, and the
# Open-Meteo weather filter into the database on every start.
apply_provider() {
    docker cp "$SCRIPT_DIR/open-webui/weather.py" "$NAME:/tmp/open-webui-weather.py"
    docker exec -i -e "ARC_API_KEY=$API_KEY" "$NAME" python3 - "$PROVIDER_URL" "$STT_URL" /tmp/open-webui-weather.py < "$SCRIPT_DIR/open-webui/config.py"
}

ensure_tinyasr() {
    if curl -fsS -m 1 "http://127.0.0.1:${TINYASR_PORT}/health" >/dev/null 2>&1; then
        return 0
    fi
    if [[ -x "$TINYASR_DIR/serve.sh" ]]; then
        "$TINYASR_DIR/serve.sh"
        return
    fi
    echo "TinyASR STT is not running on port ${TINYASR_PORT}."
    echo "Start it with: $TINYASR_DIR/serve.sh"
}

probe_stt() {
    docker exec -i "$NAME" python3 - "$STT_URL" <<'PY'
import sys
import urllib.error
import urllib.request

url = sys.argv[1].rstrip("/").removesuffix("/v1") + "/health"
try:
    with urllib.request.urlopen(url, timeout=5) as response:
        response.read()
except (urllib.error.URLError, TimeoutError) as exc:
    print(f"unreachable: {exc}")
    raise SystemExit(1)
print("ok")
PY
}

probe_provider() {
    docker exec -i -e "ARC_API_KEY=$API_KEY" "$NAME" python3 - "$PROVIDER_URL" <<'PY'
import json
import os
import sys
import urllib.error
import urllib.request

url = sys.argv[1].rstrip("/") + "/models"
headers = {}
if os.environ.get("ARC_API_KEY"):
    headers["Authorization"] = "Bearer " + os.environ["ARC_API_KEY"]
try:
    with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=5) as response:
        payload = json.load(response)
except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as exc:
    print(f"unreachable: {exc}")
    raise SystemExit(1)

models = [item.get("id") for item in payload.get("data", []) if item.get("id")]
print(",".join(models) if models else "no-models")
PY
}

if container_exists; then
    extra_hosts="$(inspect_container -f '{{json .HostConfig.ExtraHosts}}' "$NAME")"
    [[ "$extra_hosts" == *host.docker.internal* ]] || die "$NAME exists without host.docker.internal. Remove that container and re-run."
    container_running || docker start "$NAME" >/dev/null
    UI_PORT="$(published_ui_port)"
else
    create_container
fi

wait_http "http://127.0.0.1:${UI_PORT}/" 90 || die "Open WebUI did not become ready on port $UI_PORT."

ensure_tinyasr
ensure_lingua

config_state="$(apply_provider | tail -n 1)"
if [[ "$config_state" == "changed" ]]; then
    docker restart "$NAME" >/dev/null
    wait_http "http://127.0.0.1:${UI_PORT}/" 90 || die "Open WebUI did not become ready after applying the saved config."
fi

# Seed the guest once an admin exists. The waiter logs until that signup happens.
docker cp "$SCRIPT_DIR/open-webui/guest.toml" "$NAME:/tmp/open-webui-guest.toml"
docker cp "$SCRIPT_DIR/open-webui/seed_guest.py" "$NAME:/tmp/open-webui-seed-guest.py"
docker exec -d "$NAME" python3 /tmp/open-webui-seed-guest.py /tmp/open-webui-guest.toml

echo "Open WebUI: http://127.0.0.1:${UI_PORT}"
echo "Provider: ${PROVIDER_URL} (llama.cpp, auth none)"
if models="$(probe_provider)"; then
    echo "llama-server models: $models"
else
    echo "llama-server is not reachable from the container yet."
    echo "Start a model with: $HOME/dotfiles/inference/arc/start-model.sh [--port ${MODEL_PORT}] <modelname-or-hf-link>"
    echo "If llama-server is already running, restart it so it also listens on the Docker bridge."
fi
echo "Speech-to-text: ${STT_URL}/audio/transcriptions (TinyASR)"
if probe_stt >/dev/null; then
    echo "TinyASR STT is reachable from the container."
else
    echo "TinyASR STT is not reachable from the container yet."
    echo "Start it with: $TINYASR_DIR/serve.sh"
fi
