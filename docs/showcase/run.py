#!/usr/bin/env python3
"""lcb.py FILE.jsonl — run control requests from a JSON-lines file ({"method":..., "params":...} or {"sleep": s})."""
import json, os, socket, sys, time
from pathlib import Path


# Largest control reply we accept (a screenshot response can carry a base64 image), after twice
# that the connection is closed instead of buffering further.
MAX_RESPONSE = 128 << 20

def _jsonl_path(arg):
    """Resolve the CLI file argument; require an existing readable regular file."""
    path = Path(arg).resolve()
    if not path.is_file():
        sys.exit(f"not a readable file: {arg}")
    try:
        path.open("rb").close()
    except OSError:
        sys.exit(f"not a readable file: {arg}")
    return path

def _token():
    """The app's control token (docs/control-protocol.md, Authentication); never printed."""
    chosen = os.environ.get("LOCALPHOTO_CONTROL_TOKEN")
    if chosen:
        return chosen
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if os.name == "nt":
        folder = Path.home() / ".localphoto"
    elif runtime:
        folder = Path(runtime) / "localphoto"
    else:
        folder = Path.home() / ".cache" / "localphoto"
    try:
        return (folder / "control-7980.token").read_text().strip()
    except OSError:
        sys.exit("no control token for port 7980: start the app with --control 7980")

def call(method, params):
    s = socket.create_connection(("127.0.0.1", 7980), timeout=180)
    auth = {"id": 0, "method": "auth", "params": {"token": _token()}}
    s.sendall((json.dumps(auth) + "\n").encode())
    # The answer to the handshake, a short line of its own: nothing else is sent before it.
    answer = bytearray()
    while not answer.endswith(b"\n") and len(answer) < 4096:
        c = s.recv(1)
        if not c: break
        answer.extend(c)
    if not json.loads(answer or b"{}").get("ok"):
        sys.exit("the app refused the control token, or has too many connections")
    s.sendall((json.dumps({"id": 1, "method": method, "params": params}) + "\n").encode())
    buf = bytearray()
    while not (len(buf) and buf[-1:] == b"\n"):
        c = s.recv(1 << 20)
        if not c: break
        # a hostile server must not make a client buffer or pay quadratic copies forever (CWE-407)
        if len(buf) + len(c) > MAX_RESPONSE:
            s.close()
            return {"ok": False, "error": f"response exceeds {MAX_RESPONSE} bytes"}
        buf.extend(c)
    return json.loads(buf)
for line in open(_jsonl_path(sys.argv[1])):
    line = line.strip()
    if not line or line.startswith("#"): continue
    r = json.loads(line)
    if "sleep" in r:
        time.sleep(r["sleep"]); continue
    out = call(r["method"], r.get("params", {}))
    print(r["method"], json.dumps(out)[:160])
