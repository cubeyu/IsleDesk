#!/usr/bin/env python3
"""推送清单预演闸：把 merge-manifest.json 里那串 base64 真落成一棵树，再核树的 sha。

为什么要这一闸：写路径走 Git Data API 时，真正发到 github 的是清单里的 base64，
不是本地分支。清单是某个 base 时生成的 —— 如果 base 已被 CI 回写推进、某个文件在
生成清单之后又改过、或者 mode 写错成 100644（`tools/qa/ledger_check_negctl.sh`
是 100755），POST /git/trees 照样会成，落下去的树却跟本地跑过门禁的那棵不是同一棵。
这种错在远端看不出来：commit 有、文件也在，只是多/少/旧了几个字节。

本闸在推之前掐五件事：
  1. 结构：repo / base_main / steps / files 字段齐全，steps 非空；
  2. base 认得：base_main 必须是本地已有的提交，且它的树等于 step.base_tree
     （对不上 = 清单是在另一个 main 头上生成的，推上去会丢别人的提交）；
  3. 每个文件：path 合法且同一步内不重复、mode 在白名单、b64 严格解码后算出的
     git blob sha 等于清单里的 sha（对不上 = 内容被改过或编码写歪）；
  4. 落树复算：在 base_main 的干净 worktree 里写下这些文件、git add -A、
     git write-tree，结果必须等于清单的 tree（不等 = 会推出一棵没验过的树）；
  5. --gate：在那棵树上跑仓库门禁的五步（fmt / host clippy / test / msvc clippy /
     msvc check），全绿才算这串字节验过。原来只跑 Linux 三步 —— 于是
     `#[cfg(windows)]` 里的错在这道闸里完全不可见，推上去只能等 CI 的 Windows
     job 抓（第六十七批就是这么逮到两处真缺陷的）。msvc 目标没装时不静默跳过，
     直接判红并说清装哪个。

落树这一支认「删文件」：step 里可带 `dels: [{path, mode, sha}]`（sha 是被删掉的那个
blob，Git Data API 侧靠 tree 条目 sha:null 表达）。四条断言：结构合规、与 files 不重叠、
底稿树里真有这份内容、落树后它必须真没了。底稿树按步取：第 0 步是 base_main 的树，
第 i>0 步是第 i-1 步刚 write-tree 出来的那棵 —— 多步清单里后者本机不一定有，
所以只能边落边核（第一百批补；此前第 1 步起的删除只核形状，删一个上一步树里
根本不存在的路径会静默判绿）。多步清单还要求 base_tree 串成链：
第 i 步的 base_tree 必须等于第 i-1 步的 tree，否则删除核的不是它要叠的那棵树。

删除本身是不可逆的，所以带删除的清单默认判红，要显式加 `--allow-dels` 才放行。
（推送脚本 `apply-merges.ps1` 自第一百零三批起认 `dels`：`dels` 逐条转成同一棵树里
`sha: null` 的条目，dry-run 会打「删 N 项」；它只在探测仓 `cubeyu/isled-dels-probe`
上端到端验过一次，IsleDesk main 上一次都没推过删除 —— 核不到的就别当验过。）

用法：
    python3 tools/qa/manifest_preview.py <manifest.json>
    python3 tools/qa/manifest_preview.py <manifest.json> --base 3c5c9945 --gate
    python3 tools/qa/manifest_preview.py <manifest.json> --work /tmp/preview --keep

退出码：0 全过；1 清单不一致；2 结构不认识；3 git 操作失败；4 --gate 有红（含 msvc 目标没装）。
"""

import argparse
import base64
import binascii
import hashlib
import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path

SHA1_RE = "0123456789abcdef"
MODES = {"100644", "100755"}          # 120000 符号链接本项目不用，遇到直接拒
MSVC_TARGET = "x86_64-pc-windows-msvc"


class Bad(Exception):
    """清单自身不一致。"""


class GitFail(Exception):
    """git 操作失败（与清单无关，是环境问题）。"""


def git(repo, *args, check=True):
    p = subprocess.run(["git", "-c", "core.quotepath=false", "-C", repo, *args],
                       capture_output=True, text=True)
    if check and p.returncode != 0:
        raise GitFail(f"git {' '.join(args[:2])} rc={p.returncode}: "
                      f"{(p.stderr or p.stdout).strip()[:300]}")
    return p


def is_sha(s, n=(40,)):
    return isinstance(s, str) and len(s) in n and all(c in SHA1_RE for c in s)


def blob_sha(data):
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def check_shape(m):
    if not isinstance(m, dict):
        raise Bad("清单顶层不是对象")
    if not isinstance(m.get("repo"), str) or "/" not in m["repo"]:
        raise Bad("清单缺 repo（形如 cubeyu/IsleDesk）")
    if not is_sha(m.get("base_main")):
        raise Bad("清单 base_main 不是 40 位 sha")
    steps = m.get("steps")
    if not isinstance(steps, list) or not steps:
        raise Bad("清单 steps 为空")
    for i, s in enumerate(steps):
        if not isinstance(s, dict):
            raise Bad(f"step {i} 不是对象")
        for k in ("parents", "message", "base_tree", "tree", "files"):
            if k not in s:
                raise Bad(f"step {i} 缺字段 {k}")
        if not isinstance(s["parents"], list) or not s["parents"]:
            raise Bad(f"step {i} parents 为空")
        for p in s["parents"]:
            if not is_sha(p):
                raise Bad(f"step {i} parents 里有不是 sha 的值：{p!r}")
        if s["parents"][0] != m["base_main"]:
            raise Bad(f"step {i} 首父 {s['parents'][0][:8]} ≠ base_main "
                      f"{m['base_main'][:8]}")
        if len(s["parents"]) != 1:
            raise Bad(f"step {i} 有 {len(s['parents'])} 个父提交；本项目只用单父，"
                      "多父清单需要另外推演合并树")
        if not str(s["message"]).strip():
            raise Bad(f"step {i} message 为空")
        for k in ("base_tree", "tree"):
            if not is_sha(s[k]):
                raise Bad(f"step {i} {k} 不是 40 位 sha")
        if not isinstance(s["files"], list):
            raise Bad(f"step {i} files 不是数组")
        dels = s.get("dels", [])
        if dels is None:
            dels = []
        if not isinstance(dels, list):
            raise Bad(f"step {i} dels 不是数组")
        if not s["files"] and not dels:
            raise Bad(f"step {i} files 与 dels 都为空")


def check_path(path):
    if not isinstance(path, str) or not path.strip():
        raise Bad("文件 path 为空")
    if path.startswith("/") or path.startswith("\\") or ":" in path[:3]:
        raise Bad(f"path 是绝对路径：{path}")
    parts = path.split("/")
    if any(p in ("", ".", "..") for p in parts):
        raise Bad(f"path 有空段/点段：{path}")
    return path


def check_files(step):
    """逐文件核 mode / b64 / sha，返回 [(path, mode, bytes)]。"""
    seen = {}
    out = []
    for f in step["files"]:
        if not isinstance(f, dict):
            raise Bad("files 里有非对象元素")
        for k in ("path", "mode", "sha", "b64"):
            if k not in f:
                raise Bad(f"文件条目缺字段 {k}：{f.get('path')!r}")
        path = check_path(f["path"])
        if path in seen:
            raise Bad(f"同一步里 path 重复：{path}")
        seen[path] = True
        if f["mode"] not in MODES:
            raise Bad(f"mode 不在白名单：{path} → {f['mode']}（只认 100644/100755）")
        if not is_sha(f["sha"]):
            raise Bad(f"sha 不是 40 位十六进制：{path}")
        try:
            raw = base64.b64decode(f["b64"], validate=True)
        except (binascii.Error, ValueError) as e:
            raise Bad(f"b64 解码失败：{path}（{e}）")
        got = blob_sha(raw)
        if got != f["sha"]:
            raise Bad(f"sha 对不上：{path}\n"
                      f"    清单 sha {f['sha']}\n"
                      f"    实际 sha {got}（{len(raw)} 字节）")
        out.append((path, f["mode"], raw))
    return out


def check_dels(step, file_paths):
    """逐条核删除条目，返回 [(path, mode, sha)]。

    删除条目只记「base 里原本是哪一份」（mode + blob sha），不带内容 —— Git Data API
    靠 POST /git/trees 里 sha:null 表达删除。同一路径既写又删是自相矛盾的清单。
    """
    seen = {}
    out = []
    for f in step.get("dels") or []:
        if not isinstance(f, dict):
            raise Bad("dels 里有非对象元素")
        for k in ("path", "mode", "sha"):
            if k not in f:
                raise Bad(f"删除条目缺字段 {k}：{f.get('path')!r}")
        path = check_path(f["path"])
        if path in seen:
            raise Bad(f"同一步里删除 path 重复：{path}")
        if path in file_paths:
            raise Bad(f"同一路径既要写又要删：{path}（清单自己在打架）")
        seen[path] = True
        if f["mode"] not in MODES:
            raise Bad(f"删除条目的 mode 不在白名单：{path} → {f['mode']}")
        if not is_sha(f["sha"]):
            raise Bad(f"删除条目的 sha 不是 40 位十六进制：{path}")
        out.append((path, f["mode"], f["sha"]))
    return out


def check_dels_against(repo, treeish, dels, where):
    """要删的东西在底稿树里必须真有，而且就是清单说的那一份。

    where 当状语整段拼进去：「但 base 树里」（第 0 步）或「但上一步写出的树里」（后续步）。

    对不上有三种现实来源：清单是在另一个 main 头上生成的；那个文件在生成清单之后又被
    改过/删过了；多步清单里某一步删的是另一棵树上的东西。三种情况下推上去的树都不是
    预演过的那棵。
    """
    if not dels:
        return
    have = tree_entries(repo, treeish)
    for path, mode, sha in dels:
        ent = have.get(path)
        if ent is None:
            raise Bad(f"清单说删 {path}，{where}没有这个文件"
                      "（删一个不存在的东西 = 清单看的是另一棵树）")
        if ent != (mode, sha):
            raise Bad(f"清单说删 {path}，{where}的不是这个内容\n"
                      f"    清单 {mode} {sha[:8]}\n"
                      f"    实际 {ent[0]} {ent[1][:8]}"
                      "（生成清单之后那个文件又改过？）")


def check_chain(prev_tree, step, i):
    """第 i 步声明自己叠在哪棵树上，必须就是第 i-1 步真写出来的那棵。

    这一条不成立时，后一步的删除核的不是它要叠的树 —— 在预演里可能照样绿（落树复算
    比的是最终整棵树，而删除没落上去时那棵树恰好还是清单写的那棵）。
    """
    if step["base_tree"] != prev_tree:
        raise Bad(f"step {i} 说自己叠在 {step['base_tree'][:8]} 上，但第 {i - 1} 步写出来的"
                  f"是 {prev_tree[:8]}（多步清单的 base_tree 必须串成链）")


def tree_entries(repo, treeish):
    """<treeish> 的全量展开，返回 {path: (mode, sha)}。"""
    p = git(repo, "ls-tree", "-r", "--full-tree", treeish)
    out = {}
    for line in p.stdout.splitlines():
        if not line.strip():
            continue
        meta, _, path = line.partition("\t")
        mode, _type, sha = meta.split(" ")
        out[path] = (mode, sha)
    return out


def diff_entries(want, got, label):
    """want/got 都是 {path: (mode, sha)}，返回人话差异列表。"""
    msgs = []
    for path in sorted(set(want) - set(got)):
        msgs.append(f"  缺 {path}（清单有，预演树没有）")
    for path in sorted(set(got) - set(want)):
        msgs.append(f"  多 {path}（预演树有，清单没有）")
    for path in sorted(set(want) & set(got)):
        if want[path] != got[path]:
            msgs.append(f"  不符 {path}：清单 {want[path][0]} {want[path][1][:8]}"
                        f" / 预演 {got[path][0]} {got[path][1][:8]}")
    if msgs:
        raise Bad(f"{label}：预演树与清单不一致（{len(msgs)} 处）\n" + "\n".join(msgs))


def make_worktree(repo, base, parent):
    parent = Path(parent)
    parent.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="preview-", dir=parent))
    shutil.rmtree(work)                     # worktree add 要求目标不存在或为空
    git(repo, "worktree", "add", "--detach", str(work), base)
    return work


def drop_worktree(repo, work, keep):
    if keep:
        print(f"  （--keep：预演树留在 {work}）")
        return
    git(repo, "worktree", "remove", "--force", str(work), check=False)
    git(repo, "worktree", "prune", check=False)


def apply_step(repo, work, step, files, dels):
    for path, mode, raw in files:
        dst = work / path
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_bytes(raw)
        if mode == "100755":
            dst.chmod(dst.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    for path, _mode, _sha in dels:
        dst = work / path
        if dst.exists():
            dst.unlink()                    # 删真了 git add -A 才会把删除记进索引
    git(work, "add", "-A")
    p = git(work, "write-tree")
    got = p.stdout.strip()
    want = tree_entries(repo, step["tree"])
    have = tree_entries(repo, got)
    # 逐文件核一遍。这一步不能只看整棵树相不相等：清单里多一个会被 .gitignore
    # 吞掉的路径（*.log、target/ 下），git add -A 会静默跳过，整棵树的 sha 还是对的
    # —— 树里本来就没那个文件。2026-12-21 的负控第 12 条就是这么照出来的。
    for path, mode, raw in files:
        ent = have.get(path)
        if ent is None:
            raise Bad(f"清单列了但预演树里没有：{path}\n"
                      "    （被 .gitignore 吞掉？git add -A 会静默跳过，"
                      "POST /git/trees 也不会报）")
        want_sha = blob_sha(raw)
        if ent != (mode, want_sha):
            raise Bad(f"预演树里的 {path} 不对：{ent[0]} {ent[1][:8]}"
                      f" ≠ 清单 {mode} {want_sha[:8]}")
    # 删除的那一半单独核：树里还留着它 = 这一条删除没落到树上（POST /git/trees 那边
    # 得给 sha:null 才算删，少写一条就静默成「什么都没删」）。
    for path, _mode, _sha in dels:
        if path in have:
            raise Bad(f"清单说删 {path}，但预演树里还在：{have[path][0]} "
                      f"{have[path][1][:8]}")
    diff_entries(want, have, "落树复算")
    return got


def gate_env(target_dir):
    """门禁子进程的环境。PATH 前面挂上 ~/.cargo/bin —— 这一份同时给 rustup 探测
    和 cargo 五步用，两边才不会各看一个 rustup。"""
    env = dict(os.environ)
    env["CARGO_TARGET_DIR"] = str(target_dir)
    env.setdefault("PATH", "")
    env["PATH"] = os.path.expanduser("~/.cargo/bin") + ":" + env["PATH"]
    return env


def msvc_target_installed(env):
    """msvc 目标装没装。rustup 不在就返回 None（说不清，不装懂）。

    两处踩过：
    - rustup 根本不在时 subprocess 抛 FileNotFoundError，不走退出码 —— 异常原先
      一路穿到 main 的 ``except FileNotFoundError``，被报成「清单文件读不到」rc 2，
      「缺 rustup」这条判红分支永远走不到。
    - 原先这里不带 env，探的是调用者的 PATH，而 cargo 五步用的是 run_gate 里那份
      挂过 ~/.cargo/bin 的。两边不是一个 rustup，探测结论就管不住真正跑的那两步。
    两处都是第九十五批负控第 14、15 条造出来才看见的。
    """
    try:
        p = subprocess.run(["rustup", "target", "list", "--installed"],
                           capture_output=True, text=True, env=env)
    except OSError:
        return None
    if p.returncode != 0:
        return None
    return MSVC_TARGET in p.stdout.split()


def cargo_installed(env):
    """cargo 在不在。按 gate 自己那份 PATH 找，跟下面五次 subprocess 看的是同一处。

    原先没有这一道：cargo 不在时 subprocess.run 抛 FileNotFoundError，穿透到 main 的
    兜底被报成「清单文件读不到：[Errno 2] … 'cargo'」rc 2 —— 清单明明是对的，人却去查
    清单。与第九十五批 rustup 那条是同一类错（异常不走退出码）。
    """
    return shutil.which("cargo", path=env.get("PATH")) is not None


def run_gate(work, target_dir):
    env = gate_env(target_dir)
    # 五步都靠 cargo。它不在就一步也验不了，判红 —— 不许静默把这一棵树当「验过」。
    if not cargo_installed(env):
        print("  gate 找不到 cargo，五步都跑不了，判红（别把没验的当验过）")
        return ["gate(缺 cargo)"]
    plan = [
        ("fmt", ["cargo", "fmt", "--all", "--", "--check"]),
        ("clippy", ["cargo", "clippy", "--workspace", "--all-targets", "--",
                    "-D", "warnings"]),
        ("test", ["cargo", "test", "--workspace"]),
    ]
    # msvc 两步：`#[cfg(windows)]` 的接线只有这条能覆盖。目标没装时整闸判红，
    # 不静默跳过 —— 跳过会让这棵树以「gate 全绿」的名义推上去。
    ready = msvc_target_installed(env)
    if ready is False:
        print(f"  gate msvc 目标未装：rustup target add {MSVC_TARGET}")
        return ["msvc(目标未装)"]
    if ready is None:
        print("  gate 找不到 rustup，msvc 两步没法跑，判红（别把没验的当验过）")
        return ["msvc(缺 rustup)"]
    plan += [
        ("msvc-clippy", ["cargo", "clippy", "--target", MSVC_TARGET, "--workspace",
                         "--all-targets", "--", "-D", "warnings"]),
        ("msvc-check", ["cargo", "check", "--target", MSVC_TARGET, "--workspace",
                        "--all-targets"]),
    ]
    bad = []
    for name, cmd in plan:
        t0 = time.monotonic()
        p = subprocess.run(cmd, cwd=str(work), env=env, capture_output=True, text=True)
        took = time.monotonic() - t0
        tail = (p.stdout + p.stderr).strip().splitlines()[-3:]
        print(f"  gate {name} rc={p.returncode} {took:.1f}s")
        for line in tail:
            print(f"    | {line}")
        if p.returncode != 0:
            bad.append(name)
    return bad


def main():
    ap = argparse.ArgumentParser(add_help=True)
    ap.add_argument("manifest")
    ap.add_argument("--repo", default=str(Path(__file__).resolve().parents[2]),
                    help="本地仓库根（默认本脚本上两级）")
    ap.add_argument("--base", default=None, help="要求 base_main 等于这个提交")
    ap.add_argument("--work", default=None, help="预演 worktree 的父目录（默认临时目录）")
    ap.add_argument("--target-dir", default=None, help="--gate 用的 CARGO_TARGET_DIR")
    ap.add_argument("--gate", action="store_true",
                   help="在预演树上跑五步门禁 fmt/clippy/test/msvc clippy/msvc check")
    ap.add_argument("--keep", action="store_true", help="跑完不删预演 worktree")
    ap.add_argument("--allow-dels", action="store_true",
                    help="清单含删除时放行（默认判红：删除不可逆，必须显式确认）")
    a = ap.parse_args()

    repo = os.path.abspath(a.repo)
    try:
        m = json.loads(Path(a.manifest).read_text(encoding="utf-8"))
        check_shape(m)
        base = m["base_main"]

        # 2. base 认得，且树对得上
        if git(repo, "cat-file", "-e", f"{base}^{{commit}}", check=False).returncode != 0:
            raise Bad(f"base 认不得：{base} 不在本地仓库里（先 git fetch）")
        base_tree = git(repo, "rev-parse", f"{base}^{{tree}}").stdout.strip()
        if base_tree != m["steps"][0]["base_tree"]:
            raise Bad(f"base 树对不上：清单 base_tree {m['steps'][0]['base_tree'][:8]} "
                      f"≠ 本地 {base[:8]} 的树 {base_tree[:8]}")
        if a.base:
            want = git(repo, "rev-parse", f"{a.base}^{{commit}}",
                       check=False).stdout.strip()
            if not want:
                raise Bad(f"--base {a.base} 认不得")
            if want != base:
                raise Bad(f"清单 base_main {base[:8]} ≠ --base {want[:8]}："
                          "清单是在另一个 main 头上生成的，得重新生成")

        nfiles = sum(len(s["files"]) for s in m["steps"])
        ndels = sum(len(s.get("dels") or []) for s in m["steps"])
        print(f"清单 {a.manifest}：{len(m['steps'])} step / {nfiles} 文件 / "
              f"{ndels} 删除 / base {base[:8]} / tree {m['steps'][-1]['tree'][:8]}")
        if ndels and not a.allow_dels:
            raise Bad(f"清单含 {ndels} 条删除，含删除的清单必须显式加 --allow-dels 才放行 ——"
                      " 删除不可逆，推上去就不再是预演。"
                      "推送脚本 apply-merges.ps1 自第一百零三批起认 dels，"
                      "但删除只在探测仓验过，没在 main 上真推过")

        # 3. 逐文件核 sha，删除条目核结构与第 0 步的底稿
        allfiles = []
        for i, step in enumerate(m["steps"]):
            files = check_files(step)
            dels = check_dels(step, {p for p, _m, _b in files})
            if i == 0:      # 第 0 步的底稿就是 base_main；后续步的底稿要等落树
                check_dels_against(repo, base, dels, "但 base 树里")
            allfiles.append((i, step, files, dels))
        print(f"  sha 全部吻合 {nfiles}/{nfiles}（b64 严格解码后复算）"
              + (f"；删除 {ndels} 条在底稿树里核到" if ndels else ""))

        # 4. 落树复算
        parent = a.work or tempfile.mkdtemp(prefix="manifest-preview-")
        work = make_worktree(repo, base, parent)
        ok_codes = 0
        prev_tree = None
        try:
            for i, step, files, dels in allfiles:
                if i > 0:
                    # 第 i>0 步的底稿是上一步刚写出来的那棵树。只能在这里核：
                    # 落树之前那棵树还不存在。少这一道，删一个上一步树里根本没有的
                    # 路径会静默判绿 —— apply_step 的 unlink 见不到文件就跳过，
                    # 而「树里还在吗」那一问也答得上（本来就不在）。
                    check_chain(prev_tree, step, i)
                    check_dels_against(repo, prev_tree, dels, "但上一步写出的树里")
                got = apply_step(repo, work, step, files, dels)
                print(f"  step {i} 落树复算 {got[:8]} == 清单 {step['tree'][:8]}"
                      + (f"（含删 {len(dels)}）" if dels else ""))
                ok_codes += 1
                prev_tree = got
            # 5. 门禁
            bad = []
            if a.gate:
                tdir = a.target_dir or str(Path(parent) / "target")
                print(f"  --gate 在 {work} 上跑，CARGO_TARGET_DIR={tdir}")
                bad = run_gate(work, tdir)
        finally:
            drop_worktree(repo, work, a.keep)

        if bad:
            print(f"FAIL 清单一致，但 gate 红：{', '.join(bad)}")
            return 4
        tail = "五步 gate 全绿" if a.gate else "未跑 gate（没给 --gate）"
        dele = f" / 删 {ndels}" if ndels else ""
        print(f"OK  {nfiles} 文件{dele} / base {base[:8]} / 树 {ok_codes} 步复算一致 / {tail}")
        return 0
    except Bad as e:
        print(f"FAIL {e}")
        return 1
    except GitFail as e:
        print(f"GIT  {e}")
        return 3
    except FileNotFoundError as e:
        print(f"FAIL 清单文件读不到：{e}")
        return 2


if __name__ == "__main__":
    sys.exit(main())
