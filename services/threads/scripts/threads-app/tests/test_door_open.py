"""The board's door handshake against an OPEN welcome (0.1.27).

A daemon that still serves keyless clients (`auth_required: false`) may also
offer the v2 challenge while it holds a key. A board holding the key proves it
exactly as against a closed door and checks the daemon's proof back before
anything else is sent; an open welcome with NO challenge is still refused while
a key is held. The same rule as `shapewire::door::respond`."""

from __future__ import annotations

import asyncio
import json
import os
import secrets

from threads_tui import api

KEY = "5f1e0c9a7b3d2e4f6a8b0c1d2e3f4a5b6c7d8e9f0a1b2c3d4e5f6a7b8c9d0e1f"


class _Ws:
    """A scripted socket: `recv` plays the welcome, then answers an auth."""

    def __init__(self, welcome: dict, server_key: str | None) -> None:
        self.welcome = welcome
        self.server_key = server_key
        self.sent: list[dict] = []
        self._welcomed = False

    async def recv(self) -> str:
        if not self._welcomed:
            self._welcomed = True
            return json.dumps(self.welcome)
        auth = self.sent[-1]
        p = auth["proof"]
        sn = self.welcome["challenge"]["server_nonce"]
        return json.dumps({"type": "auth_ack", "ok": True, "bearer": "b",
                           "server_mac": api._door_mac(self.server_key, "server", sn, p["client_nonce"])})

    async def send(self, raw: str) -> None:
        self.sent.append(json.loads(raw))


def _welcome(*, required: bool, challenge: bool) -> dict:
    w = {"type": "welcome", "proto": 1, "daemon": "threads", "daemon_version": "x",
         "boot_id": "b1", "auth_required": required}
    if not required:
        w["bearer"] = "open"
    if challenge:
        w["challenge"] = {"v": 2, "alg": "hmac-sha256", "server_nonce": secrets.token_hex(32)}
        w["auth_methods"] = ["proof-v2", "key"] if not required else ["proof-v2"]
    else:
        w["auth_methods"] = ["key"]
    return w


def _handshake(ws: _Ws, key: str | None):
    saved = {k: os.environ.get(k) for k in ("THREADS_SECRET", "THREADS_CONFIG")}
    os.environ["THREADS_CONFIG"] = "/nonexistent/threads-config.toml"
    if key:
        os.environ["THREADS_SECRET"] = key
    else:
        os.environ.pop("THREADS_SECRET", None)
    try:
        a = api.Api()
        try:
            asyncio.run(a._handshake(ws))
            return None
        except api.DaemonUnavailable as e:
            return str(e)
    finally:
        for k, v in saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v


def test_an_open_welcome_offering_the_challenge_is_proved_both_ways():
    ws = _Ws(_welcome(required=False, challenge=True), KEY)
    assert _handshake(ws, KEY) is None
    assert [f["type"] for f in ws.sent] == ["auth"], ws.sent
    assert ws.sent[0]["method"] == "proof-v2" and "secret" not in ws.sent[0], ws.sent


def test_an_open_welcome_with_a_wrong_proof_back_is_refused_and_nothing_else_is_sent():
    ws = _Ws(_welcome(required=False, challenge=True), KEY.replace("5", "6"))
    why = _handshake(ws, KEY)
    assert why and "could not prove" in why, why
    assert [f["type"] for f in ws.sent] == ["auth"], ws.sent


def test_an_open_welcome_without_a_challenge_is_refused_while_a_key_is_held():
    ws = _Ws(_welcome(required=False, challenge=False), KEY)
    why = _handshake(ws, KEY)
    assert why and "needs no door key" in why, why
    assert ws.sent == []


def test_a_keyless_board_still_uses_an_open_door_and_a_closed_door_is_unchanged():
    ws = _Ws(_welcome(required=False, challenge=True), KEY)
    assert _handshake(ws, None) is None and ws.sent == []
    ws = _Ws(_welcome(required=True, challenge=True), KEY)
    assert _handshake(ws, KEY) is None
    assert ws.sent[0]["method"] == "proof-v2"
