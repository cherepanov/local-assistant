# Usage: config.py PROVIDER_URL STT_URL WEATHER_FILTER [TTS_URL]
# ARC_API_KEY, when set, is sent to the model server.
# Writes the local stack's settings into Open WebUI's saved config.
import json
import os
import sqlite3
import sys
import time

url = sys.argv[1]
api_key = os.environ.get("ARC_API_KEY", "")
wanted = {
    "openai.enable": True,
    "openai.api_base_urls": [url],
    "openai.api_keys": [api_key],
    "openai.api_configs": {
        "0": {
            "enable": True,
            "tags": [],
            "prefix_id": "",
            "model_ids": [],
            "connection_type": "local",
            "auth_type": "bearer" if api_key else "none",
            "provider": "llama.cpp",
            "api_type": "chat_completions",
        }
    },
    # Native tool calling otherwise sends every built-in tool schema on
    # each chat and overflows a local llama-server context window.
    "ollama.base_urls": [],
    "chat.tool_search.enable": True,
    "web.search.enable": True,
    "web.search.engine": "duckduckgo",
    "audio.stt.engine": "openai",
    "audio.stt.model": "tinyasr",
    "audio.stt.openai.api_base_url": sys.argv[2],
    "audio.stt.openai.api_key": "tinyasr",
    "audio.stt.openai.api_request_format": "multipart",
}
if len(sys.argv) > 4:
    wanted.update({
        "audio.tts.engine": "openai",
        "audio.tts.model": "supertonic-3",
        "audio.tts.voice": "F1",
        "audio.tts.openai.api_base_url": sys.argv[4],
        "audio.tts.openai.api_key": "supertonic",
    })

con = sqlite3.connect("/app/backend/data/webui.db")
cur = con.cursor()
changed = False
now = int(time.time())

def upsert(key, value):
    global changed
    row = cur.execute("SELECT value FROM config WHERE key = ?", (key,)).fetchone()
    current = json.loads(row[0]) if row and isinstance(row[0], str) else (row[0] if row else None)
    if current != value:
        cur.execute(
            """
            INSERT INTO config(key, value, updated_at) VALUES (?, ?, ?)
            ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
            """,
            (key, json.dumps(value), now),
        )
        changed = True

for key, value in wanted.items():
    upsert(key, value)

row = cur.execute("SELECT value FROM config WHERE key = ?", ("models.default_metadata",)).fetchone()
metadata = json.loads(row[0]) if row and isinstance(row[0], str) else (row[0] if row else {})
if not isinstance(metadata, dict):
    metadata = {}
capabilities = dict(metadata.get("capabilities") or {})
capabilities["web_search"] = True
feature_ids = list(metadata.get("defaultFeatureIds") or [])
if "web_search" not in feature_ids:
    feature_ids.append("web_search")
metadata["capabilities"] = capabilities
metadata["defaultFeatureIds"] = feature_ids
upsert("models.default_metadata", metadata)

# Native tool calling needs the model to emit tool_calls. The local
# coder model writes the call into the reply instead, so web search
# never runs. Legacy mode searches first and then asks for an answer.
row = cur.execute("SELECT value FROM config WHERE key = ?", ("models.default_params",)).fetchone()
params = json.loads(row[0]) if row and isinstance(row[0], str) else (row[0] if row else {})
if not isinstance(params, dict):
    params = {}
params["function_calling"] = "legacy"
upsert("models.default_params", params)

weather_source = open(sys.argv[3], encoding="utf-8").read()
weather_id = "open_meteo_weather"
weather_meta = json.dumps({"description": "Answer weather questions from Open-Meteo."})
admin = cur.execute("SELECT id FROM user WHERE role = 'admin' ORDER BY created_at LIMIT 1").fetchone()
row = cur.execute(
    "SELECT content, meta, is_active, is_global FROM function WHERE id = ?",
    (weather_id,),
).fetchone()
# No admin exists on a fresh install; the filter is global either way.
if (
    row is None
    or row[0] != weather_source
    or row[1] != weather_meta
    or row[2] != 1
    or row[3] != 1
):
    cur.execute(
        """
        INSERT INTO function(id, user_id, name, type, content, meta, valves, is_active, is_global, updated_at, created_at)
        VALUES (?, ?, ?, 'filter', ?, ?, NULL, 1, 1, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            type = excluded.type,
            content = excluded.content,
            meta = excluded.meta,
            is_active = 1,
            is_global = 1,
            updated_at = excluded.updated_at
        """,
        (weather_id, admin[0] if admin else None, "Open-Meteo weather", weather_source, weather_meta, now, now),
    )
    changed = True

con.commit()
print("changed" if changed else "unchanged")
