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

不支持「删文件」：清单只表达写与改。上游 make_manifest.py 用 diff --name-only
取路径，删掉的文件会先在 ls-tree 那一步 assert 掉，到不了这里。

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
        if not s["files"]:
            raise Bad(f"step {i} files 为空")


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


def apply_step(repo, work, step, files):
    for path, mode, raw in files:
        dst = work / path
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_bytes(raw)
        if mode == "100755":
            dst.chmod(dst.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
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
    diff_entries(want, have, "落树复算")
    return got


def msvc_target_installed():
    """msvc 目标装没装。rustup 不在就返回 None（说不清，不装懂）。"""
    p = subprocess.run(["rustup", "target", "list", "--installed"],
                       capture_output=True, text=True)
    if p.returncode != 0:
        return None
    return MSVC_TARGET in p.stdout.split()


def run_gate(work, target_dir):
    env = dict(os.environ)
    env["CARGO_TARGET_DIR"] = str(target_dir)
    env.setdefault("PATH", "")
    env["PATH"] = os.path.expanduser("~/.cargo/bin") + ":" + env["PATH"]
    plan = [
        ("fmt", ["cargo", "fmt", "--all", "--", "--check"]),
        ("clippy", ["cargo", "clippy", "--workspace", "--all-targets", "--",
                    "-D", "warnings"]),
        ("test", ["cargo", "test", "--workspace"]),
    ]
    # msvc 两步：`#[cfg(windows)]` 的接线只有这条能覆盖。目标没装时整闸判红，
    # 不静默跳过 —— 跳过会让这棵树以「gate 全绿」的名义推上去。
    ready = msvc_target_installed()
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
        print(f"清单 {a.manifest}：{len(m['steps'])} step / {nfiles} 文件 / "
              f"base {base[:8]} / tree {m['steps'][-1]['tree'][:8]}")

        # 3. 逐文件核 sha
        allfiles = []
        for i, step in enumerate(m["steps"]):
            files = check_files(step)
            allfiles.append((i, step, files))
        print(f"  sha 全部吻合 {nfiles}/{nfiles}（b64 严格解码后复算）")

        # 4. 落树复算
        parent = a.work or tempfile.mkdtemp(prefix="manifest-preview-")
        work = make_worktree(repo, base, parent)
        ok_codes = 0
        try:
            for i, step, files in allfiles:
                got = apply_step(repo, work, step, files)
                print(f"  step {i} 落树复算 {got[:8]} == 清单 {step['tree'][:8]}")
                ok_codes += 1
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
        print(f"OK  {nfiles} 文件 / base {base[:8]} / 树 {ok_codes} 步复算一致 / {tail}")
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
