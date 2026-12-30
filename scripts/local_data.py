"""Screen package contents for local build markers without disclosing matches."""
import getpass
import os
from pathlib import Path
import re
import unicodedata


def normalize(text):
    text = unicodedata.normalize("NFC", text.casefold()).replace("\\", "/")
    return re.sub(r"/{2,}", "/", text) if "//" in text else text


def check_local_data(name, data):
    paths = ("/Users/", "/private/", "/opt/homebrew/", Path.cwd(),
             Path(__file__).resolve().parents[1])
    markers = [("path", normalize(str(path))) for path in paths]
    account = normalize(getpass.getuser())
    hosted = os.environ.get("GITHUB_ACTIONS") == "true"
    if hosted:
        # Ordinary build account names also occur in licences and source paths.
        user = re.escape(account)
        identity = re.compile(
            rf"/home/{user}(?![\w.-])|(?<![\w.+-]){user}@|"
            rf"\b(?:user|username|account|owner)\s*[:=]\s*['\"]?{user}(?![\w.-])"
        )
    else:
        markers.append(("account", account))

    # A UTF-16 string in a binary can start at either byte alignment.
    for codec, offset in (("utf-8", 0), ("utf-16le", 0), ("utf-16le", 1),
                          ("utf-16be", 0), ("utf-16be", 1)):
        text = normalize(data[offset:].decode(codec, errors="replace"))
        if re.search(r"[a-z]:/(?:a|hostedtoolcache|profiles|documents and settings)/", text):
            raise ValueError(f"{name}: possible local path")
        for kind, marker in markers:
            if marker in text:
                raise ValueError(f"{name}: possible local {kind}")
        if hosted and account in text and identity.search(text):
            raise ValueError(f"{name}: possible local account")
