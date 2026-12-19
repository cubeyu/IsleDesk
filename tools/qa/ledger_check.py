#!/usr/bin/env python3
"""台账与版本一致性机械校验（CI 里跑，红了就是文档漂移，不是代码坏了）。

查四件事，全部是「同一事实被写了两遍，两遍不一致」这一类错：
  1. §1 快照的「已合并 PR」数 == §4 表头 `### 已合并（N）` == 表内实际数据行数；
  2. §4 「已合并」与「待开」两张表的编号各自唯一、不重复；
  3. 版本三处一致：Cargo.toml 的 [workspace.package] version、ci.yml 的 env VERSION、
     tools/package.ps1 的默认 -Version；且 CHANGELOG.md 台账第一行是同一个版本；
  4. §3 里声称 `已合并(PR #N)` 的 N，必须真的出现在 §4「已合并」表里。

用法：
    python3 tools/qa/ledger_check.py            # 在仓库根跑
    python3 tools/qa/ledger_check.py --root .   # 指定仓库根

退出码：0 全过；1 有不一致（逐条打印）；2 文件结构没找到（表格被改名/删了）。
"""

import argparse
import re
import sys
from pathlib import Path

PROGRESS = "docs/进度.md"


class Fail(Exception):
    pass


def read(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except FileNotFoundError:
        raise Fail(f"找不到 {path}")


def section(lines, prefix):
    """取以 prefix 开头的小节（到下一个同级或更高级标题为止）。"""
    start = next((i for i, l in enumerate(lines) if l.startswith(prefix)), None)
    if start is None:
        raise Fail(f"文档里找不到以 {prefix!r} 开头的小节")
    level = len(prefix) - len(prefix.lstrip("#"))
    end = len(lines)
    for i in range(start + 1, len(lines)):
        l = lines[i]
        if l.startswith("#"):
            n = len(l) - len(l.lstrip("#"))
            if n <= level:
                end = i
                break
    return start, end


def table_numbers(lines, start, end):
    """取一张表首列是纯数字的行号。"""
    nums = []
    for i in range(start + 1, end):
        l = lines[i]
        if not l.startswith("| "):
            if l.startswith("#"):
                break
            continue
        cell = l.split("|")[1].strip()
        if cell.isdigit():
            nums.append(int(cell))
    return nums


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", default=".")
    root = Path(ap.parse_args().root)
    problems = []

    try:
        text = read(root / PROGRESS)
    except Fail as e:
        print(f"FAIL {e}")
        return 2

    lines = text.split("\n")

    # ---- 1 & 2：§4 两张表
    try:
        s4, e4 = section(lines, "## 4.")
        s_merged, e_merged = section(lines[s4:e4], "### 已合并（")
        s_merged += s4
        e_merged += s4
        s_pend, e_pend = section(lines[s4:e4], "### 待开（")
        s_pend += s4
        e_pend += s4
    except Fail as e:
        print(f"FAIL {e}")
        return 2

    header = lines[s_merged]
    m = re.search(r"### 已合并（(\d+)）", header)
    if not m:
        print(f"FAIL 表头不是 `### 已合并（N）` 形式：{header!r}")
        return 2
    header_n = int(m.group(1))
    merged = table_numbers(lines, s_merged, e_merged)
    pending = table_numbers(lines, s_pend, e_pend)

    if len(merged) != header_n:
        problems.append(
            f"§4 表头写 {header_n} 条，表内实际 {len(merged)} 行数据（缺 {header_n - len(merged)} 行或多 {len(merged) - header_n} 行）"
        )
    if len(set(merged)) != len(merged):
        dup = sorted({n for n in merged if merged.count(n) > 1})
        problems.append(f"§4「已合并」表编号有重复：{dup}")
    if len(set(pending)) != len(pending):
        dup = sorted({n for n in pending if pending.count(n) > 1})
        problems.append(f"§4「待开」表编号有重复：{dup}")

    s1, e1 = section(lines, "## 1.")
    snap = next(
        (l for l in lines[s1:e1] if l.startswith("| 已合并 PR |")), None
    )
    if snap is None:
        problems.append("§1 快照里找不到「已合并 PR」这一行")
    else:
        m1 = re.search(r"\*{0,4}(\d+)\*{0,4}", snap.split("|")[2])
        if not m1:
            problems.append(f"§1「已合并 PR」单元格里读不出数字：{snap[:80]!r}")
        else:
            snap_n = int(m1.group(1))
            if snap_n != len(merged):
                problems.append(
                    f"§1 写 已合并 PR = {snap_n}，§4 表内实际 {len(merged)} 行、表头 {header_n}"
                )

    # ---- 3：版本三处 + CHANGELOG
    try:
        toml = read(root / "Cargo.toml")
        ci = read(root / ".github/workflows/ci.yml")
        ps1 = read(root / "tools/package.ps1")
        changelog = read(root / "CHANGELOG.md")
    except Fail as e:
        print(f"FAIL {e}")
        return 2

    mt = re.search(r"\[workspace\.package\][^\[]*?version\s*=\s*\"([^\"]+)\"", toml, re.S)
    mc = re.search(r"^\s*VERSION:\s*([\d.]+)\s*$", ci, re.M)
    mp = re.search(r"\$Version\s*=\s*'([\d.]+)'", ps1)
    if not (mt and mc and mp):
        print("FAIL 版本号读不到（Cargo.toml / ci.yml env VERSION / package.ps1 默认值 至少一处格式不对）")
        return 2
    vt, vc, vp = mt.group(1), mc.group(1), mp.group(1)
    if not (vt == vc == vp):
        problems.append(f"版本三处不一致：Cargo.toml={vt} ci.yml={vc} package.ps1={vp}")

    cl = re.search(r"^\|\s*\*\*([\d.]+)\*\*\s*\|", changelog, re.M)
    if not cl:
        problems.append("CHANGELOG.md 台账里找不到第一行（`| **x.y.z** |`）")
    elif cl.group(1) != vt:
        problems.append(f"CHANGELOG 台账首版 {cl.group(1)} 与 Cargo.toml {vt} 不一致")

    # ---- 4：§3 的「已合并(PR #N)」必须在 §4 表里
    s3, e3 = section(lines, "## 3.")
    claimed = set()
    for l in lines[s3:e3]:
        for n in re.findall(r"已合并\(PR\s*#(\d+)", l):
            claimed.add(int(n))
    ghost = sorted(n for n in claimed if n not in set(merged))
    if ghost:
        problems.append(f"§3 声称 已合并(PR #N) 但 §4 表里没有这些编号：{ghost}")

    if problems:
        for p in problems:
            print(f"FAIL {p}")
        print(f"\n{len(problems)} 处不一致。台账改了数字就得同时改表内行；版本改了就得三处一起改。")
        return 1

    print(
        f"OK  §4 已合并 {len(merged)} 行（表头 {header_n}）/ 待开 {len(pending)} 行 / "
        f"§1 {len(merged)} / 版本 {vt}（三处一致）/ §3 引用 PR {len(claimed)} 个全部在表内"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
