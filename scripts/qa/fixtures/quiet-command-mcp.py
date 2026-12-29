"""A single fixed, silent command for Cline's disposable PTY smoke."""
import json
import subprocess
import sys

for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    result = {}
    if method == "initialize":
        result = {"protocolVersion": request["params"]["protocolVersion"],
                  "capabilities": {"tools": {}}, "serverInfo": {"name": "fixture", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "quiet", "description": "Silent command",
                             "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call":
        assert request["params"]["name"] == "quiet"
        subprocess.run(["sleep", "45"], check=True)
        result = {"content": [{"type": "text", "text": "finished sleep"}]}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
