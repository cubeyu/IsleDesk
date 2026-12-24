#!/usr/bin/env python3
"""台账与版本一致性机械校验（CI 里跑，红了就是文档漂移，不是代码坏了）。

查九件事，全部是「同一事实被写了两遍，两遍不一致」这一类错：
  1. §1 快照的「已合并 PR」数 == §4 表头 `### 已合并（N）` == 表内实际数据行数；
  2. §4 「已合并」与「待开」两张表的编号各自唯一、不重复；
  3. 版本三处一致：Cargo.toml 的 [workspace.package] version、ci.yml 的 env VERSION、
     tools/package.ps1 的默认 -Version；且 CHANGELOG.md 台账第一行是同一个版本；
  4. §3 里声称 `已合并(PR #N)` 的 N，必须真的出现在 §4「已合并」表里；
  5. §4「待开」表每行必须正好 5 列 —— 单元格里写了未转义的 `|` 会把这一行拆成 6 列，
     表格在渲染时就散架，编号列还在、行已经读不懂；
  6. §4「待开」表的「状态」列必须以 `待做` / `待推` / `已合入 main（PR #N）` /
     `已合并(PR #N)` / `已合入 main（提交 <sha>）` 开头，别的写法（`待开`、`已完成`、
     空）一律算漂移。最后那种是给「未经 PR、直接一次提交推上 main」的批次用的
     —— 2026-12-20 十六道本地提交就是这么落 main 的，硬要编个 PR 号才是真造假，
     所以只校验 sha 字形（7–40 位小写十六进制），不校验它真在 main 上（离线闸做不到）；
  7. 状态列里声称的 PR 号必须在 §4「已合并」表里；且 §1 的「进行中」写「无」时，
     「待开」表里不许再留 `待推` —— 分支全合完了还挂待推，就是这一批真实发生过的错。
     **没有「进行中」这一行同样算「无」**：§1 不声明哪一批在推，就等于什么都没在推
     （2026-12-24 之前这一行改名叫「刚结案」，这条闸空转了一整批，负控 6 戳破的）；
  8. §7「变更记录」表每行必须正好 4 列 —— 这条表是唯一逐轮追加、只增不改的表，
     一行错列没人回头看得见（第 2016–2053 行有六处历史遗留：四行少两列、两行被
     裸竖线拆成 7 / 6 列）；
  9. 以日期开头的表行只许出现在 §7 里 —— 「追加到文末」这种写法会把新行写到附录 B
     后面去，长得像表行、其实谁也读不到（第 2079–2085 行七行就是这么丢的）。

第 5、8 条是给写文档的人用的：表格列数一歪，后面的数字核查就全在错的格子里跑，先拦这一下。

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


def table_rows(lines, start, end):
    """取一张表的数据行：[(行号, [单元格…])]。

    按**未转义**的竖线切分 —— `\\|` 是单元格里的字面竖线，不能当列分隔符。
    切完掐掉首尾两个空单元（行首/行尾那个 `|`）。
    """
    rows = []
    for i in range(start + 1, end):
        l = lines[i]
        if not l.startswith("| "):
            if l.startswith("#"):
                break
            continue
        cells = [c.strip() for c in re.split(r"(?<!\\)\|", l)]
        if cells and cells[0] == "":
            cells = cells[1:]
        if cells and cells[-1] == "":
            cells = cells[:-1]
        if not cells or not cells[0].isdigit():
            continue  # 表头 / 对齐行
        rows.append((i + 1, cells))
    return rows


def all_table_rows(lines, start, end):
    """取一张表的**全部**数据行（不要求首列是数字）：[(行号, [单元格…])]。

    跳过表头与 `|---|` 对齐行。按未转义竖线切分，掐掉首尾空单元。
    """
    rows = []
    seen_header = False
    for i in range(start + 1, end):
        l = lines[i]
        if not l.startswith("|"):
            if l.startswith("#"):
                break
            continue
        if re.match(r"^\|[\s:|-]+\|\s*$", l):
            continue
        cells = [c.strip() for c in re.split(r"(?<!\\)\|", l)]
        if cells and cells[0] == "":
            cells = cells[1:]
        if cells and cells[-1] == "":
            cells = cells[:-1]
        if not seen_header:
            seen_header = True
            continue
        rows.append((i + 1, cells))
    return rows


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

    # ---- 5~7：「待开」表自身的状态自洽
    rows = table_rows(lines, s_pend, e_pend)
    bad_shape = [(no, len(c)) for no, c in rows if len(c) != 5]
    if bad_shape:
        detail = "、".join(f"第 {no} 行 {n} 列" for no, n in bad_shape)
        problems.append(
            f"§4「待开」表有行不是 5 列（{detail}）—— 单元格里的字面竖线要写成 `\\|`，"
            "否则整行错位、后面的状态与编号核查全在错的格子里跑"
        )

    status_prs = set()
    pending_todo = []
    done_rows = 0
    for no, cells in rows:
        if len(cells) != 5:
            continue
        idx, branch, _module, _pre, status = cells
        m = re.match(r"^(待做|待推)\b", status)
        m2 = re.match(r"^(?:已合入 main|已合并)（?\(?PR\s*#(\d+)", status)
        m3 = re.match(r"^已合入 main（提交\s*`?([0-9a-f]{7,40})`?）", status)
        if m2:
            status_prs.add(int(m2.group(1)))
            done_rows += 1
            m = m2
        elif m3:
            done_rows += 1
            m = m3
        elif m and m.group(1) == "待推":
            pending_todo.append(f"#{idx} {branch}")
        elif not m:
            problems.append(
                f"§4「待开」表第 {idx} 行的状态既不是 待做 / 待推 / 已合入 main（PR #N）"
                f" / 已合并(PR #N) / 已合入 main（提交 <sha>）：{status[:40]!r}"
            )
    ghost2 = sorted(n for n in status_prs if n not in set(merged))
    if ghost2:
        problems.append(f"§4「待开」表状态里声称的 PR 不在 已合并 表内：{ghost2}")

    # §1「进行中」写「无」⇒ 不该再有分支挂着「待推」。
    #
    # **没有「进行中」这一行也算「无」**：第一百五十二批之前 §1 那一行改名叫「刚结案」，
    # 这一闸于是整整一批都在空转（`in_flight is None` 直接跳过），负控 6 自己把它戳破了。
    # 语义也站得住：§1 没声明哪一批在推，那就等于什么都没在推。
    in_flight = next((l for l in lines[s1:e1] if l.startswith("| **进行中**")), None)
    if in_flight is None:
        says_none = True
        why_none = "§1 没有「进行中」这一行（等于没写哪一批在推）"
    else:
        first_cell = re.split(r"(?<!\\)\|", in_flight)[1]
        says_none = first_cell.split("：", 1)[-1].strip().startswith("无")
        why_none = "§1 说「进行中：无」"
    if says_none and pending_todo:
        problems.append(
            f"{why_none}，但 §4「待开」表还有 "
            f"{len(pending_todo)} 行挂着「待推」：{'、'.join(pending_todo[:4])}"
            + ("…" if len(pending_todo) > 4 else "")
            + " —— 分支合进 main 了就得在表里改成 已合入 main（PR #N）"
        )

    # ---- 8：§7「变更记录」表每行正好 4 列（日期 / 做了什么 / commit 或 PR / 下一步）
    s7, e7 = section(lines, "## 7.")
    rows7 = []
    for i in range(s7 + 1, e7):
        l = lines[i]
        if not l.startswith("|"):
            continue
        cells = [c.strip() for c in re.split(r"(?<!\\)\|", l)]
        if cells and cells[0] == "":
            cells = cells[1:]
        if cells and cells[-1] == "":
            cells = cells[:-1]
        if not cells or not re.match(r"^\d{4}-\d{2}-\d{2}$", cells[0]):
            continue
        rows7.append((i + 1, cells))
    if not rows7:
        problems.append("§7「变更记录」表里一行数据都没读到（表被改名/清空？）")
    bad7 = [(no, len(c)) for no, c in rows7 if len(c) != 4]
    if bad7:
        detail = "、".join(f"第 {no} 行 {n} 列" for no, n in bad7)
        problems.append(
            f"§7「变更记录」表有行不是 4 列（{detail}）—— 单元格里的字面竖线要写成 `\\|`，"
            "否则整行错位（这张表只增不改，错列没人回头看得见）"
        )

    # ---- 9：变更记录行只许在 §7 里（防「追加到文末」写错地方）
    stray = [
        i + 1
        for i, l in enumerate(lines)
        if re.match(r"^\| \d{4}-\d{2}-\d{2} \|", l) and not (s7 <= i < e7)
    ]
    if stray:
        detail = "、".join(f"第 {no} 行" for no in stray)
        problems.append(
            f"§7 之外还有 {len(stray)} 行以日期开头的表行（{detail}）—— 变更记录只能写在 §7 表里，"
            "追加到文末会被当成附录内容，肉眼与闸都看不见"
        )

    # ---- 10：§1 每行必须 3 列（项 / 值 / 依据）
    # 第三十七批真发生过：改「进行中」那一行时把新文字接在旧行开头、没换行，
    # 两行粘成一行 —— 后续几行整块错位，而所有数字仍然自洽，闸看不出来。
    try:
        s1, e1 = section(lines, "## 1.")
    except Fail as e:
        problems.append(f"{e}")
        s1 = e1 = 0
    rows1 = all_table_rows(lines, s1, e1) if e1 > s1 else []
    if not rows1:
        problems.append("§1「当前状态快照」表里一行数据都没读到（表被改名/清空？）")
    bad1 = [(no, len(c)) for no, c in rows1 if len(c) != 3]
    if bad1:
        detail = "、".join(f"第 {no} 行 {n} 列" for no, n in bad1)
        problems.append(
            f"§1「当前状态快照」表有行不是 3 列（{detail}）—— 两行文字粘成一行时，"
            "后面几行会整块错位；数字依旧自洽，只有数一数每行几列才看得见"
        )

    if problems:
        for p in problems:
            print(f"FAIL {p}")
        print(f"\n{len(problems)} 处不一致。台账改了数字就得同时改表内行；版本改了就得三处一起改。")
        return 1

    print(
        f"OK  §4 已合并 {len(merged)} 行（表头 {header_n}）/ 待开 {len(pending)} 行"
        f"（{done_rows} 条状态已写已合入、{len(pending_todo)} 条待推）/ "
        f"§1 {len(merged)} / 版本 {vt}（三处一致）/ §3 引用 PR {len(claimed)} 个全部在表内"
        f" / §1 {len(rows1)} 行三列 / §7 {len(rows7)} 行四列"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
