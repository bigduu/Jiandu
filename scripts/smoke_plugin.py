#!/usr/bin/env python3
"""Smoke a built/extracted CLI using only a fresh temporary data directory."""

import argparse
import hashlib
import json
import os
import secrets
import queue
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def smoke_shared_encoder(binary):
    """Prove the shipped executable uses Bamboo even on runners without model files."""
    key = secrets.token_hex(32)
    model = "minilm-l12-v2-e8f8c211-zh-en-106185-int8-384-v1"
    inputs = []

    class Encoder(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, data):
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            nonce = self.headers.get("x-bamboo-minilm-nonce", "")
            if self.path != "/api/v1/local/minilm" or len(nonce) != 64:
                return self.send_error(400)
            self.reply(hashlib.sha256((model + nonce + key).encode()).hexdigest().encode())

        def do_POST(self):
            if self.path != "/api/v1/local/minilm" or self.headers.get("x-bamboo-minilm") != key:
                return self.send_error(403)
            body = json.loads(self.rfile.read(int(self.headers["content-length"])))
            if body["model"] != model or body["truncate"] is not True:
                return self.send_error(400)
            inputs.extend(body["input"])
            self.reply(json.dumps({"model": model, "vectors": [[1] + [0] * 383]}).encode())

    source, query = "red mountain", "红山"
    requests = [
        {"action": "replace", "semantic": True, "sources": [{"id": "doc", "steps": [{"text": source}]}]},
        {"action": "query", "query": query, "limit": 1, "chars": 100},
    ]
    with ThreadingHTTPServer(("127.0.0.1", 0), Encoder) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            result = subprocess.run([str(binary), "passages"], capture_output=True, check=True, timeout=20,
                                    env=dict(os.environ, BAMBOO_MINILM_KEY=key,
                                             BAMBOO_MINILM_PORT=str(server.server_port)),
                                    input=b"".join(json.dumps(r).encode() + b"\n" for r in requests))
        finally:
            server.shutdown()
            thread.join(timeout=5)
    index, hits = map(json.loads, result.stdout.splitlines())
    if (inputs != [source, query] or index != {"ok": True, "semantic": True, "vectors": 1}
            or [hit["source"] for hit in hits] != ["doc"]):
        raise ValueError("release must support shared semantic passages without local weights")


def smoke(binary, version):
    smoke_shared_encoder(binary)
    with tempfile.TemporaryDirectory(prefix="jiandu-plugin-smoke-") as temporary:
        root = Path(temporary) / "memory"
        for flag in ("--version", "-V"):
            result = subprocess.run([str(binary), flag], capture_output=True, text=True, timeout=15, check=True)
            if result.stdout != f"jiandu {version}\n" or result.stderr:
                raise ValueError(f"unexpected CLI version output for {flag}")
        help_result = subprocess.run([str(binary), "--help"], capture_output=True, text=True, timeout=15, check=True)
        if "--data-dir" not in help_result.stdout or root.exists():
            raise ValueError("CLI help or isolated data root check failed")
        process = subprocess.Popen([str(binary), "--data-dir", str(root)], stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        responses = queue.Queue()

        def read():
            for line in process.stdout:
                try:
                    responses.put(json.loads(line))
                except ValueError as error:
                    responses.put(error)

        reader = threading.Thread(target=read, daemon=True)
        reader.start()

        def send(value):
            process.stdin.write(json.dumps(value) + "\n")
            process.stdin.flush()

        def receive(request_id):
            deadline = time.monotonic() + 15
            while True:
                response = responses.get(timeout=max(0, deadline - time.monotonic()))
                if isinstance(response, Exception):
                    raise response
                if response.get("id") == request_id:
                    if "error" in response:
                        raise ValueError("MCP protocol error: " + json.dumps(response["error"]))
                    return response["result"]

        try:
            send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25", "capabilities": {},
                "clientInfo": {"name": "jiandu-package-smoke", "version": "1"}}})
            initialized = receive(1)
            if initialized["serverInfo"]["name"] != "jiandu" or initialized["serverInfo"]["version"] != version:
                raise ValueError("built binary identity differs from the candidate version")
            send({"jsonrpc": "2.0", "method": "notifications/initialized"})
            send({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
            tools = receive(2)["tools"]
            if [tool["name"] for tool in tools] != ["memory"]:
                raise ValueError("expected the single Jiandu memory tool")
            schema = json.dumps(tools[0]["inputSchema"])
            for action in ("reflect", "lessons"):
                if json.dumps(action) not in schema or action not in initialized["instructions"]:
                    raise ValueError(f"missing learning action or instructions for {action}")
            if root.exists():
                raise ValueError("startup or tool discovery unexpectedly initialized memory")
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
            reader.join(timeout=5)
            process.stdout.close()
            process.stderr.close()
        if process.returncode != 0:
            raise ValueError("Jiandu did not exit cleanly after MCP EOF")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--version", required=True)
    arguments = parser.parse_args()
    smoke(arguments.binary.resolve(strict=True), arguments.version)
    print("verified shared encoder, CLI help, exact CLI and MCP versions, one memory tool, and no store initialization")
