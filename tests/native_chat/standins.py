"""Private GIO login handler and local Codex stdio stand-in."""

import http.client
import json
import os
import sys
from pathlib import Path
from urllib.parse import urlsplit


def get(url):
    assert url.scheme == "http" and url.hostname == "127.0.0.1"
    assert url.port and url.port >= 1024
    conn = http.client.HTTPConnection("127.0.0.1", url.port, timeout=5)
    conn.request("GET", url.path + "?" + url.query, headers={"Connection": "close"})
    response = conn.getresponse()
    response.read()
    conn.close()
    return response.status, response.getheader("Location")


def authorize(url, home):
    start = urlsplit(url)
    assert start.netloc == "127.0.0.1:39155" and start.path in ("/authorize", "/api/accounts/authorize")
    status, location = get(start)
    assert status == 302
    callback = urlsplit(location)
    assert callback.path == ("/callback" if start.path == "/authorize" else "/auth/callback")
    status, _ = get(callback)
    assert status == 200
    with (home / "callback.log").open("a") as log:
        print("done", file=log)


def backend(home):
    for line in sys.stdin:
        request = json.loads(line)
        method = request.get("method")
        if "id" not in request or not method:
            continue
        with (home / "codex.log").open("a") as log:
            print(method, file=log)
        result = {}
        if method == "account/read":
            result = dict(account=None, requiresOpenaiAuth=False)
        elif method in ("thread/list", "threadSection/list", "model/list", "mcpServerStatus/list"):
            result = dict(data=[], nextCursor=None)
        print(json.dumps(dict(id=request["id"], result=result)), flush=True)


if __name__ == "__main__":
    home = Path(os.environ["HOME"])
    if not __debug__ or home.parent != Path("/tmp") or not home.name.startswith("native-chat-"):
        raise SystemExit("Use the isolated launcher.")
    if sys.argv[1:] == ["backend"]:
        backend(home)
    elif len(sys.argv) == 3 and sys.argv[1] == "login":
        authorize(sys.argv[2], home)
    else:
        raise SystemExit("Unknown test operation.")
