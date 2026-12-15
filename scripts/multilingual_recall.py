#!/usr/bin/env python3
"""English/Chinese retrieval over actual MCP writes and a fresh reader. No LLM."""

import argparse
import hashlib
import json
import math
import random
import statistics
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

# English title, Chinese title, English request, Chinese request, then two
# indirect descriptions. None of the requests or labels is written as metadata.
TOPICS = [
    (
        "Package manager",
        "包管理器",
        "Which package manager is used?",
        "项目用什么包管理器？",
        "dependency management tool",
        "依赖管理工具是哪一个",
    ),
    (
        "Unit testing",
        "单元测试",
        "How do I run the unit tests?",
        "如何执行单元测试？",
        "test one function in isolation",
        "单测怎么跑",
    ),
    (
        "Integration tests",
        "集成测试",
        "Where is the integration test suite?",
        "集成测试怎么跑？",
        "interoperability checks",
        "联调验证步骤",
    ),
    (
        "Code formatting",
        "代码格式化",
        "How do we format code?",
        "怎么格式化代码？",
        "source formatter",
        "统一代码排版",
    ),
    (
        "Static analysis",
        "静态分析",
        "What does static analysis report?",
        "静态分析的结果是什么？",
        "code linting",
        "代码静态检查",
    ),
    (
        "Compilation",
        "编译",
        "How do I compile this?",
        "如何编译？",
        "build from source",
        "从源码构建",
    ),
    (
        "Deployment",
        "部署",
        "How is it deployed?",
        "如何部署服务？",
        "deploy to production",
        "投产流程",
    ),
    (
        "Rollback",
        "回滚",
        "What are the rollback steps?",
        "怎么回滚？",
        "revert the release",
        "恢复上个版本",
    ),
    (
        "Database migration",
        "数据库迁移",
        "How do database migrations work?",
        "怎样做数据库迁移？",
        "schema migration",
        "迁移数据表结构",
    ),
    (
        "Backup",
        "备份",
        "When are backups taken?",
        "备份周期多长？",
        "create a safety copy",
        "保留一份副本",
    ),
    (
        "Rate limiting",
        "限流",
        "How does the rate limit work?",
        "如何设置限流？",
        "request throttling",
        "限制请求频率",
    ),
    (
        "Request timeout",
        "请求超时",
        "What is the request timeout?",
        "请求超时是多少？",
        "deadline for a response",
        "等待响应的时限",
    ),
    (
        "Retry policy",
        "重试策略",
        "What are the retry rules?",
        "重试策略怎么设？",
        "reattempt failed requests",
        "失败后再试几次",
    ),
    (
        "Log rotation",
        "日志轮转",
        "How is log rotation configured?",
        "怎样配置日志轮转？",
        "rotate logs",
        "滚动日志策略",
    ),
    (
        "Cache invalidation",
        "缓存失效",
        "How do we invalidate the cache?",
        "怎样让缓存失效？",
        "cache eviction",
        "清除旧缓存",
    ),
    (
        "Load balancing",
        "负载均衡",
        "Which load balancer is used?",
        "负载均衡怎么做？",
        "distribute incoming traffic",
        "流量分发策略",
    ),
    (
        "Health check",
        "健康检查",
        "What are the health checks?",
        "健康检查在哪里设置？",
        "health probe",
        "存活探针配置",
    ),
    (
        "Access control",
        "访问控制",
        "Where is access control managed?",
        "访问控制怎么做？",
        "permission management",
        "权限管理",
    ),
    (
        "Time zone",
        "时区",
        "What is the timezone?",
        "使用哪个时区？",
        "local clock offset",
        "本地时间偏移量",
    ),
    (
        "Release notes",
        "发布说明",
        "Where are the release notes?",
        "发布说明在哪里？",
        "changelog",
        "变更日志",
    ),
    (
        "Code review",
        "代码审查",
        "How do we review code?",
        "怎样做代码审查？",
        "peer review",
        "代码评审流程",
    ),
    (
        "Environment variables",
        "环境变量",
        "Which environment variable is required?",
        "需要设置哪些环境变量？",
        "shell variables",
        "运行环境参数",
    ),
    (
        "Dependency lockfile",
        "依赖锁文件",
        "Which lockfile is committed?",
        "依赖锁文件在哪？",
        "dependency pinning file",
        "锁定依赖版本的文件",
    ),
    (
        "Continuous integration",
        "持续集成",
        "Where is continuous integration configured?",
        "持续集成如何配置？",
        "CI pipeline",
        "自动集成流水线",
    ),
]
NEGATIVES = [
    ("building permit", "建筑许可"),
    ("medical test", "体检报告"),
    ("unit price", "单价"),
    ("package delivery", "快递包裹"),
    ("time travel", "时间旅行"),
    ("bank withdrawal", "银行取款"),
    ("meeting notes", "会议纪要"),
    ("health insurance", "医疗保险"),
    ("balancing a budget", "收支平衡"),
    ("log cabin", "木屋"),
    ("review a restaurant", "餐厅点评"),
    ("movie release date", "电影上映日期"),
    ("water migration", "水分迁移"),
    ("room temperature", "室温"),
    ("newspaper circulation", "报纸发行量"),
    ("court hearing", "法庭听证"),
    ("source of the river", "河流源头"),
    ("traffic lights", "交通信号灯"),
    ("public transport", "公共交通"),
    ("format a disk", "格式化磁盘"),
]
SERVICES = ("Orchid", "Quartz", "Nimbus", "Cedar")
PROTOCOL = "2025-11-25"


@contextmanager
def client(binary, root, session):
    with subprocess.Popen(
        [
            str(binary.resolve()),
            "--data-dir",
            str(root),
            "--project-id",
            "bench",
            "--session-id",
            session,
        ],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    ) as proc:
        serial = 0

        def rpc(method, params):
            nonlocal serial
            serial += 1
            packet = {"jsonrpc": "2.0", "method": method, "params": params}
            notify = method.startswith("notifications/")
            if not notify:
                packet["id"] = serial
            print(json.dumps(packet, ensure_ascii=False), file=proc.stdin, flush=True)
            if notify:
                return None
            for line in proc.stdout:
                response = json.loads(line)
                if response.get("id") == serial:
                    if "error" in response:
                        raise RuntimeError(response["error"])
                    return response["result"]
            raise RuntimeError("MCP reader closed early")

        def call(action, **kwargs):
            result = rpc(
                "tools/call",
                {
                    "name": "memory",
                    "arguments": {
                        "action": action,
                        **({} if action == "merge" else {"scope": "project"}),
                        **kwargs,
                    },
                },
            )
            if result.get("isError"):
                raise RuntimeError(result["content"])
            return result["structuredContent"]

        try:
            rpc(
                "initialize",
                {
                    "protocolVersion": PROTOCOL,
                    "capabilities": {},
                    "clientInfo": {"name": "recall", "version": "1"},
                },
            )
            rpc("notifications/initialized", {})
            yield call
        finally:
            proc.terminate()


def workload(language):
    docs = []
    cases = []
    for n, topic in enumerate(TOPICS):
        for service in SERVICES:
            key = f"{service}-{n}"
            title = topic[language]
            body = (
                f"{service} uses {title.lower()} profile S{n:02}."
                if language == 0
                else f"{service} 的{title}使用方案 S{n:02}。"
            )
            docs.append((key, f"{service} · {title}", body))
            for group, question in [
                ("en_to_zh" if not language else "zh_to_en", topic[3 - language]),
                ("monolingual", topic[2 + language]),
                ("indirect", topic[5 - language]),
                (
                    "mixed",
                    (
                        "请查 " + topic[0] + " 的配置"
                        if language
                        else "Find the " + topic[1] + " configuration"
                    ),
                ),
            ]:
                cases.append((group, f"{service} {question}", [key]))
        cases.append(("no_entity", topic[3 - language], [f"{s}-{n}" for s in SERVICES]))
    for q in NEGATIVES:
        cases.append(("negative", q[1 - language], []))
    random.Random(71 + language).shuffle(docs)
    random.Random(72 + language).shuffle(cases)
    return docs, cases


def run(binary, language, passes):
    docs, cases = workload(language)
    with tempfile.TemporaryDirectory() as root:
        ids = {}
        with client(binary, root, "writer") as call:
            call("rebuild")
            for key, title, body in docs:
                result = call(
                    "write",
                    type="reference",
                    title=title,
                    content=body,
                    options={"allow_merge_if_similar": False},
                )
                ids[result["memory"]["id"]] = key
        assert len(ids) == len(docs)
        with client(binary, root, "reader") as call:

            def query(text):
                start = time.perf_counter_ns()
                page = call("query", query=text, options={"limit": 5})["data"]
                elapsed = (time.perf_counter_ns() - start) / 1000
                return [ids[h["id"]] for h in page["items"]], elapsed

            _, cold = query("warmup98761")
            rows = []
            for iteration in range(passes):
                for i, (kind, q, gold) in enumerate(cases):
                    hits, elapsed = query(q)
                    assert len(hits) <= 5 and len(set(hits)) == len(hits)
                    if iteration == 0:
                        rows.append(
                            {
                                "language": ("en", "zh")[language],
                                "kind": kind,
                                "query": q,
                                "gold": gold,
                                "hits": hits,
                                "us": [],
                            }
                        )
                    assert hits == rows[i]["hits"]
                    rows[i]["us"].append(elapsed)
        return rows, cold


def stats(rows):
    times = sorted(t for row in rows for t in row["us"])
    return {
        "n": len(rows),
        "top1": sum(bool(set(r["hits"][:1]) & set(r["gold"])) for r in rows),
        "hit5": sum(bool(set(r["hits"]) & set(r["gold"])) for r in rows),
        "recall5": statistics.mean(
            len(set(r["hits"]) & set(r["gold"])) / len(r["gold"]) for r in rows
        )
        if all(r["gold"] for r in rows)
        else None,
        "nonempty": sum(bool(r["hits"]) for r in rows),
        "p50_us": statistics.median(times),
        "p95_us": times[math.ceil(len(times) * 0.95) - 1],
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--binary", required=True, type=Path)
    p.add_argument("--output", required=True, type=Path)
    p.add_argument("--passes", type=int, default=3)
    args = p.parse_args()
    if args.output.exists() or args.passes < 1:
        p.error("use a new output file and at least one pass")
    rows = []
    cold = []
    for lang in [0, 1]:
        cases, us = run(args.binary, lang, args.passes)
        rows.extend(cases)
        cold.append(us)
    groups = {
        kind: stats([r for r in rows if r["kind"] == kind])
        for kind in sorted({r["kind"] for r in rows})
    }
    result = {
        "fixture_sha256": hashlib.sha256(
            json.dumps([workload(0), workload(1)]).encode()
        ).hexdigest(),
        "groups": groups,
        "positive": stats([r for r in rows if r["gold"]]),
        "cold_us": cold,
        "rows": rows,
    }
    with args.output.open("x") as stream:
        json.dump(result, stream, ensure_ascii=False)
    print(json.dumps(groups, indent=2))


if __name__ == "__main__":
    main()
