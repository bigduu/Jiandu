"""Retrieval-only evaluation. Gold IDs never go into the lexical indexes."""

import collections
import contextlib
import hashlib
import json
import math
import os
import re
import statistics
import subprocess
import argparse
import tempfile
import time
from pathlib import Path

BIN: Path
SEED: Path
OUT: Path
DATA: Path


@contextlib.contextmanager
def client(root, session="s1", project="bench"):
    with subprocess.Popen(
        [BIN, "--data-dir", root, "--project-id", project, "--session-id", session],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf8",
    ) as p:
        num = 0

        def rpc(method, params):
            nonlocal num
            num += 1
            packet = {"jsonrpc": "2.0", "method": method, "params": params}
            if not method.startswith("notifications/"):
                packet["id"] = num
            p.stdin.write(json.dumps(packet, ensure_ascii=False) + "\n")
            p.stdin.flush()
            if "id" not in packet:
                return
            while True:
                line = p.stdout.readline()
                if not line:
                    raise RuntimeError("MCP process closed the response stream")
                response = json.loads(line)
                if response.get("id") == num:
                    break
            if "error" in response:
                raise RuntimeError(response["error"])
            return response["result"]

        def call(action, **args):
            r = rpc(
                "tools/call",
                {
                    "name": "memory",
                    "arguments": dict(action=action, scope="project", **args),
                },
            )
            if r.get("isError"):
                raise RuntimeError(r["content"])
            return r["structuredContent"]

        try:
            rpc(
                "initialize",
                {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": {"name": "bench", "version": "1"},
                },
            )
            rpc("notifications/initialized", {})
            yield call
        finally:
            p.terminate()


def load(name, sha):
    data = (DATA / name).read_bytes()
    if hashlib.sha256(data).hexdigest() != sha:
        raise ValueError(f"Unexpected SHA-256 for {name}, expected {sha}")
    return json.loads(data)


def locomo():
    samples = load(
        "locomo10.json",
        "79fa87e90f04081343b8c8debecb80a9a6842b76a7aa537dc9fdf651ea698ff4",
    )
    for item in samples:
        conv = item["conversation"]
        docs = [
            (t["dia_id"], t["speaker"], t["text"])
            for i in range(1, 100)
            for t in conv.get(f"session_{i}", [])
        ]
        keys = {d[0] for d in docs}
        assert len(keys) == len(docs)
        qs = []
        for n, q in enumerate(item["qa"]):
            cat = [
                "",
                "multi-hop",
                "temporal",
                "open-domain",
                "single-hop",
                "adversarial",
            ][q["category"]]
            refs = [
                f"D{int(a)}:{int(b)}"
                for r in q["evidence"]
                for a, b in re.findall(r"D:?(\d+):(\d+)", r)
            ]
            malformed = any(re.sub(r"D:?\d+:\d+|[;,\s]", "", r) for r in q["evidence"])
            skip = (
                "adversarial"
                if cat == "adversarial"
                else "no_label"
                if not refs
                else "invalid_label"
                if malformed or not set(refs) <= keys
                else None
            )
            qs.append(
                (
                    item["sample_id"] + "-" + str(n),
                    cat,
                    q["question"],
                    sorted(set(refs)),
                    skip,
                )
            )
        yield docs, qs


def longmem(chunk):
    samples = load(
        "longmemeval_s_cleaned.json",
        "d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442",
    )
    for q in samples:
        docs = []
        for key, turns in zip(
            q["haystack_session_ids"], q["haystack_sessions"], strict=True
        ):
            body = "\n".join(t["role"] + " " + t["content"].strip() for t in turns)
            size = chunk or len(body)
            docs.extend(
                (key, "Conversation", body[i : i + size])
                for i in range(0, len(body), size)
                if body[i : i + size].strip()
            )
        skip = "abstention" if q["question_id"].endswith("_abs") else None
        gold = sorted(set(q["answer_session_ids"]))
        assert skip or (gold and set(gold) <= {d[0] for d in docs})
        yield docs, [(q["question_id"], q["question_type"], q["question"], gold, skip)]


def seed(root, docs):
    subprocess.run(
        [SEED, root],
        input=json.dumps(
            [(title, text) for _, title, text in docs], ensure_ascii=False
        ),
        text=True,
        check=True,
    )


def rank(call, docs, query):
    found, raw, seen = [], [], set()
    opts = {"limit": 10}
    start = time.perf_counter_ns()
    while True:
        page = call("query", query=query, options=opts)["data"]
        if "cursor" not in opts:
            latency = (time.perf_counter_ns() - start) / 1e6
        for hit in page["items"]:
            idx = int(hit["id"].removeprefix("m"))
            assert idx not in seen
            seen.add(idx)
            key = docs[idx][0]
            raw.append(key)
            if key not in found:
                found.append(key)
        if len(found) >= 10 or not page.get("next_cursor"):
            break
        opts["cursor"] = page["next_cursor"]
    return found[:10], raw[:10], latency, len(raw)


def evaluate(name, groups):
    with (OUT / (name + ".jsonl")).open("w") as f:
        for i, (docs, qs) in enumerate(groups):
            with tempfile.TemporaryDirectory() as root:
                seed(root, docs)
                with client(root) as call:
                    for j, (qid, cat, query, gold, skip) in enumerate(qs):
                        ranked, raw, ms, scanned = rank(call, docs, query)
                        row = {
                            "id": qid,
                            "category": cat,
                            "gold": gold,
                            "skip": skip,
                            "ranked": ranked,
                            "raw": raw,
                            "ms": ms,
                            "cold": j == 0,
                            "entries": len(docs),
                            "scanned": scanned,
                        }
                        print(json.dumps(row), file=f)
            if (i + 1) % 50 == 0 or i == 0:
                print(name, i + 1, flush=True)
                f.flush()


def summarize(rows, field="ranked"):
    scores = collections.defaultdict(list)
    for row in rows:
        if row["skip"]:
            continue
        gold = set(row["gold"])
        rank = row[field]
        for k in (1, 3, 5, 10):
            n = len(gold.intersection(rank[:k]))
            scores[f"any@{k}"].append(int(n > 0))
            scores[f"all@{k}"].append(int(n == len(gold)))
            scores[f"recall@{k}"].append(n / len(gold))
        scores["mrr@10"].append(
            next((1 / i for i, v in enumerate(rank, 1) if v in gold), 0)
        )
    return dict(
        n=len(scores["any@3"]),
        **{k: statistics.mean(v) for k, v in scores.items() if v},
        hits3=sum(scores["any@3"]),
        complete3=sum(scores["all@3"]),
    )


def report(name):
    rows = [
        json.loads(line) for line in (OUT / (name + ".jsonl")).read_text().splitlines()
    ]
    assert len({r["id"] for r in rows}) == len(rows)
    result = {
        "total": len(rows),
        "skips": collections.Counter(r["skip"] for r in rows if r["skip"]),
        "distinct": summarize(rows),
        "raw": summarize(rows, "raw"),
        "by_type": {},
        "latency_ms": {},
    }
    for cat in sorted({r["category"] for r in rows if not r["skip"]}):
        group = [r for r in rows if r["category"] == cat]
        result["by_type"][cat] = summarize(group)
    for cold in [False, True]:
        times = sorted(r["ms"] for r in rows if r["cold"] == cold)
        if times:
            result["latency_ms"]["first" if cold else "warm"] = {
                "n": len(times),
                "p50": statistics.median(times),
                "p95": times[math.ceil(len(times) * 0.95) - 1],
            }
    (OUT / (name + ".json")).write_text(json.dumps(result, indent=2) + "\n")
    print(name, result["skips"], result["distinct"], result["latency_ms"], flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--release-dir", type=Path, default=Path("target/release"))
    parser.add_argument("--datasets", nargs="+", choices=["locomo", "session", "chunk"],
                        default=None)
    args = parser.parse_args()
    DATA = args.data
    OUT = args.output
    suffix = ".exe" if os.name == "nt" else ""
    BIN = (args.release_dir / ("jiandu" + suffix)).resolve(strict=True)
    SEED = (args.release_dir / "examples" / ("seed_recall" + suffix)).resolve(strict=True)
    OUT.mkdir(parents=True)
    for name in args.datasets or ["session", "locomo"]:
        groups = {"locomo": locomo(), "session": longmem(0), "chunk": longmem(600)}[name]
        evaluate(name, groups)
        report(name)
