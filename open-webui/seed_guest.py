# Seed the guest account from guest.toml once an admin exists.
# Usage: seed_guest.py SEED.toml
#        seed_guest.py --check SEED.toml
#        seed_guest.py --self-test
import json
import os
import sqlite3
import sys
import tempfile
import time
import tomllib
import uuid

import bcrypt

DB_PATH = os.environ.get("GUEST_SEED_DB", "/app/backend/data/webui.db")
WARN_EVERY = 15


def load_seed(path):
    with open(path, "rb") as fh:
        seed = tomllib.load(fh)
    account = seed.get("account") or {}
    for key in ("name", "email", "password", "role"):
        if not str(account.get(key) or "").strip():
            raise SystemExit(f"guest seed missing account.{key}")
    if account["role"] != "user":
        raise SystemExit("guest seed account.role must be user")
    password = account["password"]
    if len(password.encode("utf-8")) > 72:
        raise SystemExit("guest seed password is longer than 72 bytes")
    memories = seed.get("memories") or []
    if not isinstance(memories, list) or any(not isinstance(item, str) or not item.strip() for item in memories):
        raise SystemExit("guest seed memories must be a list of non-empty strings")
    settings = seed.get("settings") or {}
    if settings and not isinstance(settings.get("ui"), dict):
        raise SystemExit("guest seed settings.ui must be a table")
    return seed


def connect(path):
    con = sqlite3.connect(path, timeout=30)
    con.isolation_level = None
    con.execute("PRAGMA foreign_keys = ON")
    return con


def admin_ready(con):
    row = con.execute("SELECT 1 FROM user WHERE role = 'admin' LIMIT 1").fetchone()
    return row is not None


def guest_row(con, email):
    return con.execute("SELECT id FROM user WHERE email = ?", (email.lower(),)).fetchone()


def empty_to_none(value):
    if value is None:
        return None
    if isinstance(value, str) and not value.strip():
        return None
    return value


def seed_guest(con, seed):
    account = seed["account"]
    email = account["email"].strip().lower()
    if guest_row(con, email):
        return "present"
    if not admin_ready(con):
        return "waiting"
    profile = seed.get("profile") or {}
    settings = seed.get("settings") or {"ui": {}}
    now = int(time.time())
    user_id = str(uuid.uuid4())
    password = bcrypt.hashpw(account["password"].encode("utf-8"), bcrypt.gensalt()).decode("utf-8")
    con.execute("BEGIN IMMEDIATE")
    try:
        if guest_row(con, email):
            con.execute("COMMIT")
            return "present"
        if not admin_ready(con):
            con.execute("COMMIT")
            return "waiting"
        con.execute(
            "INSERT INTO auth(id, email, password, session_stamp) VALUES (?, ?, ?, ?)",
            (user_id, email, password, str(uuid.uuid4())),
        )
        con.execute(
            """
            INSERT INTO user(
                id, name, email, role, profile_image_url, last_active_at, updated_at, created_at,
                username, bio, gender, date_of_birth, timezone, settings
            ) VALUES (?, ?, ?, 'user', '/user.png', ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            (
                user_id,
                account["name"].strip(),
                email,
                now,
                now,
                now,
                empty_to_none(profile.get("username")),
                empty_to_none(profile.get("bio")),
                empty_to_none(profile.get("gender")),
                empty_to_none(profile.get("date_of_birth")),
                empty_to_none(profile.get("timezone")),
                json.dumps(settings),
            ),
        )
        for content in seed.get("memories") or []:
            con.execute(
                """
                INSERT INTO memory(id, user_id, content, updated_at, created_at, type)
                VALUES (?, ?, ?, ?, ?, 'user')
                """,
                (str(uuid.uuid4()), user_id, content.strip(), now, now),
            )
        con.execute("COMMIT")
    except Exception:
        con.execute("ROLLBACK")
        raise
    return "seeded"


def wait_and_seed(seed_path, db_path):
    seed = load_seed(seed_path)
    email = seed["account"]["email"].strip().lower()
    while True:
        if not os.path.exists(db_path):
            state = "waiting"
        else:
            con = connect(db_path)
            try:
                if guest_row(con, email):
                    print("guest seed: already present", flush=True)
                    return
                if admin_ready(con):
                    state = seed_guest(con, seed)
                    if state == "seeded":
                        print(f"guest seed: created {email}", flush=True)
                        return
                    if state == "present":
                        print("guest seed: already present", flush=True)
                        return
                else:
                    state = "waiting"
            finally:
                con.close()
        if state == "waiting":
            print(
                "WARNING: waiting for the first admin signup before seeding the guest account",
                flush=True,
            )
            time.sleep(WARN_EVERY)
            continue
        raise SystemExit(f"guest seed failed: {state}")


def self_test():
    seed_path = os.path.join(os.path.dirname(__file__), "guest.toml")
    seed = load_seed(seed_path)
    with tempfile.TemporaryDirectory() as tmp:
        db_path = os.path.join(tmp, "webui.db")
        con = connect(db_path)
        con.executescript(
            """
            CREATE TABLE user (
                id VARCHAR NOT NULL PRIMARY KEY,
                name VARCHAR, email VARCHAR, role VARCHAR,
                profile_image_url TEXT, last_active_at BIGINT,
                updated_at BIGINT, created_at BIGINT,
                username VARCHAR(50), bio TEXT, gender TEXT,
                date_of_birth DATE, timezone VARCHAR, settings JSON
            );
            CREATE TABLE auth (
                id VARCHAR NOT NULL PRIMARY KEY,
                email VARCHAR, password TEXT, session_stamp TEXT
            );
            CREATE TABLE memory (
                id VARCHAR NOT NULL PRIMARY KEY,
                user_id VARCHAR, content TEXT, updated_at BIGINT,
                created_at BIGINT, type VARCHAR DEFAULT 'context' NOT NULL
            );
            """
        )
        assert seed_guest(con, seed) == "waiting"
        now = int(time.time())
        con.execute(
            "INSERT INTO user(id, name, email, role, created_at, updated_at, last_active_at) VALUES (?,?,?,?,?,?,?)",
            ("admin", "Admin", "admin@example.test", "admin", now, now, now),
        )
        con.commit()
        assert seed_guest(con, seed) == "seeded"
        guest = con.execute(
            "SELECT id, role, settings FROM user WHERE email = ?",
            (seed["account"]["email"],),
        ).fetchone()
        assert guest[1] == "user"
        assert "richTextInput" in guest[2]
        memories = con.execute(
            "SELECT content FROM memory WHERE user_id = ? AND type = 'user'",
            (guest[0],),
        ).fetchall()
        assert memories
        auth = con.execute("SELECT password FROM auth WHERE id = ?", (guest[0],)).fetchone()
        assert bcrypt.checkpw(seed["account"]["password"].encode("utf-8"), auth[0].encode("utf-8"))
        assert seed_guest(con, seed) == "present"
        same = con.execute(
            "SELECT id FROM user WHERE email = ?",
            (seed["account"]["email"],),
        ).fetchone()
        assert same[0] == guest[0]
        con.close()
    print("ok")


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        self_test()
    elif len(sys.argv) == 3 and sys.argv[1] == "--check":
        load_seed(sys.argv[2])
        print("ok")
    elif len(sys.argv) == 2:
        wait_and_seed(sys.argv[1], DB_PATH)
    else:
        raise SystemExit("Usage: seed_guest.py SEED.toml | --check SEED.toml | --self-test")
