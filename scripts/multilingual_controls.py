#!/usr/bin/env python3
"""Historical cross-language controls. Queries never include caller aliases."""

import argparse
import json
import tempfile
from pathlib import Path

from multilingual_recall import client

# Beyond the software topics used by multilingual_recall.py. No service names,
# answer values or IDs appear in queries. Unknown topics are intentionally kept.
COVERED = [
    (
        "Feature flags",
        "功能开关",
        "Which feature toggle is enabled?",
        "如何打开这个特性开关",
    ),
    ("Memory leak", "内存泄漏", "Did we find memory leaks?", "定位内存泄露的原因"),
    (
        "Connection pool",
        "连接池",
        "How does connection pooling work?",
        "在哪里调连接池大小",
    ),
    ("Pull requests", "合并请求", "Where is the merge request?", "查看拉取请求"),
    (
        "Authentication",
        "身份认证",
        "Describe the authentication flow",
        "身份验证采用什么办法",
    ),
    (
        "Data retention",
        "数据留存",
        "What is the data retention period?",
        "数据保留多久",
    ),
    ("Deadlock", "死锁", "Diagnose deadlocks", "死锁怎么处理"),
    ("Error codes", "错误代码", "What is the error code?", "给我看错误码"),
]
OUTSIDE = [
    ("Disk quota", "磁盘配额", "What is the disk quota?", "磁盘配额多少"),
    ("Font size", "字号", "Which font size?", "文档字号多大"),
    ("Shipping address", "收货地址", "What is the shipping address?", "收货地址在哪"),
    ("Meeting room", "会议室", "Which meeting room?", "哪间会议室"),
    ("Annual leave", "年假", "How much annual leave?", "年假有多少天"),
    ("Invoice number", "发票号码", "Which invoice number?", "发票号码是多少"),
    (
        "Train schedule",
        "列车时刻表",
        "Where is the train schedule?",
        "在哪看列车时刻表",
    ),
    ("Allergy information", "过敏信息", "Show allergy information", "过敏信息记录在哪"),
]
# A neighboring sense should not be treated as evidence for a software task.
AMBIGUOUS = [
    ("Authentication of antique paintings", "古画真伪身份鉴定"),
    ("Traffic deadlock downtown", "十字路口的交通死锁"),
    ("Swimming pool reservation", "游泳池预订"),
    ("Pool of talented people", "人才储备"),
    ("Retention of employees", "员工留任"),
    ("Merge two PDF files", "合并两份文档"),
    ("Request a refund", "申请退款"),
    ("Toggle the bedside lamp", "打开床头灯"),
]


def controls(binary, lang):
    out = []
    with (
        tempfile.TemporaryDirectory() as root,
        client(binary, root, "controls") as call,
    ):
        call("rebuild")
        ids = []
        for i, topic in enumerate(COVERED + OUTSIDE):
            r = call(
                "write",
                type="reference",
                title=topic[lang],
                content=f"{topic[lang]} · V{i:02}",
            )
            ids.append(r["memory"]["id"])
        assert len(set(ids)) == len(ids)

        def search(q):
            return [
                ids.index(r["id"])
                for r in call("query", query=q, options={"limit": 5})["data"]["items"]
            ]

        for i, topic in enumerate(COVERED + OUTSIDE):
            q = topic[3 - lang]
            out.append(
                {
                    "case": "covered" if i < len(COVERED) else "outside",
                    "query": q,
                    "target": i,
                    "hits": search(q),
                }
            )
        for topic in AMBIGUOUS:
            q = topic[1 - lang]
            out.append(
                {"case": "ambiguous", "query": q, "target": None, "hits": search(q)}
            )
    return out


def lifecycle(binary, lang):
    # Two processes share the same project. Active-only queries must invalidate
    # the old cached page after a superseding write and after archival.
    out = []
    with (
        tempfile.TemporaryDirectory() as root,
        client(binary, root, "writer") as write,
        client(binary, root, "reader") as read,
    ):
        write("rebuild")
        for topic in COVERED:

            def put(version, title=topic[lang]):
                return write(
                    "write",
                    type="reference",
                    title=title,
                    content=f"{title} · {version}",
                )["memory"]["id"]

            def active(q=topic[3 - lang]):
                return [
                    r["id"]
                    for r in read("query", query=q, filters={"status": ["active"]})[
                        "data"
                    ]["items"]
                ]

            first = put("A01")
            initial = active() == [first]
            second = put("B02")
            write(
                "merge",
                id=second,
                content=f"{topic[lang]} · B02",
                source_memory_ids=[first],
            )
            corrected = active() == [second]
            write("purge", id=second, mode="archived")
            empty = not active()
            out.append(
                {
                    "query": topic[3 - lang],
                    "initial": initial,
                    "corrected": corrected,
                    "empty": empty,
                    "passed": initial and corrected and empty,
                }
            )
    return out


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--binary", type=Path, required=True)
    p.add_argument("--output", type=Path, required=True)
    args = p.parse_args()
    checks = controls(args.binary, 0) + controls(args.binary, 1)
    updates = lifecycle(args.binary, 0) + lifecycle(args.binary, 1)
    with args.output.open("x") as stream:
        json.dump(
            {"checks": checks, "updates": updates}, stream, ensure_ascii=False, indent=2
        )
    for k in ("covered", "outside", "ambiguous"):
        rows = [r for r in checks if r["case"] == k]
        print(
            k,
            sum(
                (r["target"] in r["hits"]) if r["target"] is not None else not r["hits"]
                for r in rows
            ),
            len(rows),
        )
    print("lifecycle", sum(r["passed"] for r in updates), len(updates))
