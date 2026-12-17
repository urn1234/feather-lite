#!/usr/bin/env python3
"""Tiny Chrome DevTools Protocol helper for testing Feather Lite.

Requires the optional `websockets` package (pip install websockets) and a
Feather Lite instance started with `--remote-debugging-port=<port>`.

Usage:
  python tools/cdp-eval.py <port> eval "<javascript expression>"
  python tools/cdp-eval.py <port> navigate <url>
  python tools/cdp-eval.py <port> targets
"""
import json
import sys
import time
import urllib.request

try:
    from websockets.sync.client import connect
except Exception as exc:  # pragma: no cover - helper only
    print(f"websockets package is required: {exc}")
    sys.exit(2)


def get_targets(port):
    with urllib.request.urlopen(f"http://127.0.0.1:{port}/json", timeout=5) as resp:
        return json.load(resp)


def pick_page(port):
    for target in get_targets(port):
        if target.get("type") == "page":
            return target
    raise SystemExit("no page target found")


class Cdp:
    def __init__(self, ws_url):
        self.ws = connect(ws_url, max_size=64 * 1024 * 1024)
        self.next_id = 0

    def call(self, method, params=None, timeout=60):
        self.next_id += 1
        call_id = self.next_id
        self.ws.send(json.dumps({"id": call_id, "method": method, "params": params or {}}))
        deadline = time.time() + timeout
        while time.time() < deadline:
            msg = json.loads(self.ws.recv(timeout=max(1.0, deadline - time.time())))
            if msg.get("id") == call_id:
                if "error" in msg:
                    raise RuntimeError(f"{method}: {msg['error']}")
                return msg.get("result", {})
        raise TimeoutError(method)

    def eval(self, expression):
        result = self.call(
            "Runtime.evaluate",
            {
                "expression": expression,
                "returnByValue": True,
                "awaitPromise": True,
                "userGesture": True,
            },
        )
        if "exceptionDetails" in result:
            raise RuntimeError(json.dumps(result["exceptionDetails"])[:800])
        return result.get("result", {}).get("value")

    def close(self):
        self.ws.close()


def main(args):
    if len(args) < 2:
        print(__doc__)
        return 1
    port = int(args[0])
    cmd = args[1]
    if cmd == "targets":
        print(json.dumps(get_targets(port), indent=2))
        return 0
    page = pick_page(port)
    cdp = Cdp(page["webSocketDebuggerUrl"])
    try:
        if cmd == "eval":
            value = cdp.eval(args[2])
            if isinstance(value, (dict, list)):
                print(json.dumps(value))
            else:
                print(value)
        elif cmd == "navigate":
            cdp.call("Page.enable")
            print(json.dumps(cdp.call("Page.navigate", {"url": args[2]})))
        else:
            print(__doc__)
            return 2
    finally:
        cdp.close()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
