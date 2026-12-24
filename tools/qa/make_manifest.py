#!/usr/bin/env python3
"""从本机分支生成 Git Data API 推送清单（正本）。

单步：python3 tools/qa/make_manifest.py <branch> <base> <out.json> [message-file]
多步：python3 tools/qa/make_manifest.py --chain <base> <out.json> <branch[:message-file]> ...
      按给出的顺序把若干分支叠成一条链，每步的 base_tree 是上一步分支的树。
      仓库根默认是本脚本上两级；换仓库用环境变量 ISLE_REPO。

清单里的两个数组：
  files  —— 加/改，path + mode + sha + b64（内容原样带上）；
  dels   —— 删，path + mode + sha（sha 是底稿里被删掉的那个 blob）。
    Git Data API 删文件靠 POST /git/trees 里给 sha: null，所以清单里只记
    「原本是哪一份」，不记内容。第九十六批补上；此前按 diff --name-only 取路径，
    删掉的文件在分支上没有 blob，直接在 assert 炸掉。

多步清单的约定（第一百零一批补上生成侧，此前只能手造）：
  - 每步 parents 一律写 base_main，串链靠 base_tree —— manifest_preview.py 的
    check_shape 就是这么要求的，它只认首父等于 base_main；
  - 第 i 步的差异取 <上一步分支> → <本步分支>，第 0 步取 base → <第一个分支>；
  - 相邻两分支必须真有祖先关系，否则「叠在上一棵树上」这句话不成立，
    打出来的清单照样能过预演（树的 sha 由差异算出，自洽），只是推上去的
    中间提交跟本地分支不是一回事。

参照 tools/qa/manifest_preview.py 验：它会把这份清单落成一棵树，再核树的 sha。

坑（2026-12-20 踩过）：文件 mode 必须按 git ls-tree 的真实值写，
不能一律 100644 —— tools/qa/ledger_check_negctl.sh 是 100755，
写错会让 POST /git/trees 的结果与本机 mktree 预演对不上。
"""
import base64
import json
import os
import pathlib
import subprocess
import sys

REPO = os.environ.get("ISLE_REPO") or str(pathlib.Path(__file__).resolve().parents[2])


def g(*a):
    return subprocess.check_output(
        ["git", "-c", "core.quotepath=false", "-C", REPO, *a]).decode().strip()


def gb(*a):
    return subprocess.check_output(["git", "-C", REPO, *a])


def msg_of(msgfile, ref=None):
    """不给 msgfile 时取提交信息：给了 ref 取那个 ref 的，没给取 HEAD 的。

    单步清单里 HEAD 通常就是要推的那个分支，所以取 HEAD 没错；但 `--chain` 一次推几步，
    HEAD 只是最后一步 —— 早先这里对所有步都取 HEAD，于是两步清单里的代码提交被写成了
    台账提交的标题（第一百三十九批实际踩到，远端 b899447 的标题因此是 docs(...)）。
    """
    if msgfile:
        return open(msgfile, encoding="utf-8").read().strip()
    return g("log", "-1", "--pretty=%B", ref or "HEAD")


def step_of(prev, branch, base_main, message):
    """把 prev → branch 这段差异写成一步清单；prev 是本步要叠上去的那棵树的提交。"""
    rows = [r for r in g("diff", "--name-status", "--no-renames", prev, branch).split("\n") if r]
    files, dels = [], []
    for row in rows:
        st, _, path = row.partition("\t")
        if st == "D":
            meta = g("ls-tree", prev, "--", path)        # 删掉的东西只剩底稿里有
            mode, _, sha = meta.split("\t")[0].split(" ")[:3]
            assert sha == g("rev-parse", f"{prev}:{path}"), path
            dels.append({"path": path, "mode": mode, "sha": sha})
            continue
        if st not in ("A", "M", "T"):
            raise SystemExit(f"不认识的状态 {st}：{path}")
        meta = g("ls-tree", branch, "--", path)          # "<mode> blob <sha>\t<path>"
        mode, _, sha = meta.split("\t")[0].split(" ")[:3]
        assert sha == g("rev-parse", f"{branch}:{path}"), path
        # 内容取提交里的 blob，不取工作树 —— 分支不一定签出在这份工作树上（多步清单常在
        # 临时 worktree 里造链），而且清单要推的就是提交里的那份，工作树脏不脏不该参与。
        raw = gb("cat-file", "blob", f"{branch}:{path}")
        got = subprocess.run(["git", "-C", REPO, "hash-object", "--stdin"],
                             input=raw, capture_output=True, check=True).stdout.decode().strip()
        assert got == sha, path
        files.append({"path": path, "mode": mode, "sha": sha,
                      "b64": base64.b64encode(raw).decode()})

    return {
        "pr": 0,
        "branch": branch,
        "parents": [base_main],
        "message": message,
        "base_tree": g("rev-parse", prev + "^{tree}"),
        "tree": g("rev-parse", branch + "^{tree}"),
        "tree_source": "本地 mktree 预演（未与远端 POST /git/trees 复核）",
        "files": files,
        "dels": dels,
    }


def write(out, base_main, steps):
    manifest = {"repo": "cubeyu/IsleDesk", "base_main": base_main, "steps": steps}
    with open(out, "w", encoding="utf-8") as f:
        json.dump(manifest, f, ensure_ascii=False, indent=1)
    nf = sum(len(s["files"]) for s in steps)
    nd = sum(len(s["dels"]) for s in steps)
    modes = sorted({f["mode"] for s in steps for f in s["files"]})
    trees = " ".join(s["tree"][:8] for s in steps)
    print(f"清单 {nf} 文件 / {nd} 删除 modes={modes} steps={len(steps)} "
          f"tree={trees} head={g('rev-parse', '--short', steps[-1]['branch'])}")


def chain(base, out, specs):
    """多步：specs 形如 ['branch', 'branch:msgfile', ...]，按提交顺序叠。"""
    base = g("rev-parse", base)
    steps, prev, prev_name = [], base, "base"
    for i, spec in enumerate(specs):
        branch, _, msgfile = spec.partition(":")
        rc = subprocess.run(
            ["git", "-C", REPO, "merge-base", "--is-ancestor", prev, branch],
            capture_output=True).returncode
        if rc != 0:
            raise SystemExit(f"第 {i} 步的 {branch} 不是第 {i - 1} 步 {prev_name} 的后代："
                             "多步清单要按提交顺序排，否则 base_tree 串不成链")
        steps.append(step_of(prev, branch, base, msg_of(msgfile or None, branch)))
        prev, prev_name = branch, branch
    write(out, base, steps)


def main():
    args = sys.argv[1:]
    if not args:
        raise SystemExit(__doc__)
    if args[0] == "--chain":
        if len(args) < 4:
            raise SystemExit("用法：--chain <base> <out.json> <branch[:msgfile]> [<branch[:msgfile]> ...]")
        chain(args[1], args[2], args[3:])
        return
    if len(args) < 3:
        raise SystemExit("用法：<branch> <base> <out.json> [message-file]")
    branch, base, out = args[0], args[1], args[2]
    base_sha = g("rev-parse", base)
    write(out, base_sha, [step_of(base_sha, branch, base_sha,
                                  msg_of(args[3] if len(args) > 3 else None))])


if __name__ == "__main__":
    main()
