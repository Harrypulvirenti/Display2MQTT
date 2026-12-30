"""Validate the schema 1 fields we consume before changing any state."""

import json
import re
import unicodedata

MAX_BYTES = 1024 * 1024
ERRORS = set("""
invalid_command payload_too_large retained_command stale unknown_profile
profile_not_allowed action_not_allowed superseded cancelled display_missing
display_ambiguous unexpected_display session_unavailable validation_failed
rolled_back recovery_failed busy internal
""".split())


def profile(value):
    # Match ProfileName in the Windows configuration. Interior spaces may be non-ASCII.
    return (isinstance(value, str) and value.strip() == value
            and 0 < len(value.encode()) <= 64
            and all(unicodedata.category(c) != "Cc" for c in value))


def unique_fields(pairs):
    data = dict(pairs)
    if len(data) != len(pairs):
        raise ValueError
    return data


def invalid_constant(value):
    raise ValueError


def decode(payload):
    if len(payload) > MAX_BYTES:
        raise ValueError
    if isinstance(payload, bytes):
        payload = payload.decode()
    if len(payload.encode()) > MAX_BYTES:
        raise ValueError
    data = json.loads(payload, object_pairs_hook=unique_fields, parse_constant=invalid_constant)
    if not isinstance(data, dict):
        raise ValueError
    return data


def unsigned(value):
    return type(value) is int and 0 <= value < 2**64


def compatible(data):
    return type(data.get("schema_version")) is int and data["schema_version"] == 1


def diagnostics(data):
    names = data.get("profiles")
    return (isinstance(names, list) and all(map(profile, names))
            and len(names) == len(set(names))
            and isinstance(data.get("allow_restore"), bool)
            and isinstance(data.get("discovery"), bool)
            and unsigned(data["ts"])
            and (data["last_error"] is None or data["last_error"] in ERRORS))


def displays(data, device_id):
    if (not unsigned(data["ts"]) or data["device_id"] != device_id
            or not isinstance(data["displays"], list)
            or (data["profile"] is not None and not profile(data["profile"]))):
        raise ValueError
    total = data["active_display_count"]
    unknown = data["unknown_active_displays"]
    if not unsigned(total) or not unsigned(unknown):
        raise ValueError
    active = {}
    primary = None
    for display in data["displays"]:
        alias = display["id"]
        if (not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", alias) or alias in active
                or not all(isinstance(display[k], bool) for k in ("active", "available", "primary"))
                or (display["active"] and not display["available"])
                or (display["primary"] and not display["active"])):
            raise ValueError
        active[alias] = display["active"]
        # State::observed reports the first configured primary, if any.
        if display["primary"] and primary is None:
            primary = alias
    if total != sum(active.values()) + unknown or data["primary_display"] != primary:
        raise ValueError
    return active


def result_error(data):
    if (not isinstance(data["success"], bool) or not isinstance(data["changed"], bool)
            or not unsigned(data["ts"]) or not unsigned(data["duration_ms"])
            or (data["actual_profile"] is not None and not profile(data["actual_profile"]))):
        raise ValueError
    if data["success"] and data["error"] is None:
        if data["action"] == "apply" and data["actual_profile"] != data["requested_profile"]:
            return "layout_mismatch"
        return None
    if (not data["success"] and data["error"]["code"] in ERRORS
            and isinstance(data["error"]["message"], str)):
        return data["error"]["code"]
    raise ValueError
