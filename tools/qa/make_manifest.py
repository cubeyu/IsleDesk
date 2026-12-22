#!/usr/bin/env python3
"""从本机分支生成 Git Data API 推送清单（正本）。

用法：python3 tools/qa/make_manifest.py <branch> <base> <out.json> [message-file]
      仓库根默认是本脚本上两级；换仓库用环境变量 ISLE_REPO。

清单里的两个数组：
  files  —— 加/改，path + mode + sha + b64（内容原样带上）；
  dels   —— 删，path + mode + sha（sha 是 base 里被删掉的那个 blob）。
    Git Data API 删文件靠 POST /git/trees 里给 sha: null，所以清单里只记
    「原本是哪一份」，不记内容。第九十六批补上；此前按 diff --name-only 取路径，
    删掉的文件在分支上没有 blob，直接在 assert 炸掉。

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


def main():
    branch, base, out = sys.argv[1], sys.argv[2], sys.argv[3]
    msg = (open(sys.argv[4], encoding="utf-8").read().strip()
           if len(sys.argv) > 4 else g("log", "-1", "--pretty=%B"))

    # 用 --name-status 分开「写」和「删」
    rows = [r for r in g("diff", "--name-status", "--no-renames", base, branch).split("\n") if r]
    files, dels = [], []
    for row in rows:
        st, _, path = row.partition("\t")
        if st == "D":
            meta = g("ls-tree", base, "--", path)        # 删掉的东西只剩 base 里有
            mode, _, sha = meta.split("\t")[0].split(" ")[:3]
            assert sha == g("rev-parse", f"{base}:{path}"), path
            dels.append({"path": path, "mode": mode, "sha": sha})
            continue
        if st not in ("A", "M", "T"):
            raise SystemExit(f"不认识的状态 {st}：{path}")
        meta = g("ls-tree", branch, "--", path)          # "<mode> blob <sha>\t<path>"
        mode, _, sha = meta.split("\t")[0].split(" ")[:3]
        assert sha == g("rev-parse", f"{branch}:{path}"), path
        assert g("hash-object", os.path.join(REPO, path)) == sha, path
        files.append({"path": path, "mode": mode, "sha": sha,
                      "b64": base64.b64encode(
                          open(os.path.join(REPO, path), "rb").read()).decode()})

    manifest = {
        "repo": "cubeyu/IsleDesk",
        "base_main": g("rev-parse", base),
        "steps": [{
            "pr": 0,
            "branch": branch,
            "parents": [g("rev-parse", base)],
            "message": msg,
            "base_tree": g("rev-parse", base + "^{tree}"),
            "tree": g("rev-parse", branch + "^{tree}"),
            "tree_source": "本地 mktree 预演（未与远端 POST /git/trees 复核）",
            "files": files,
            "dels": dels,
        }],
    }
    with open(out, "w", encoding="utf-8") as f:
        json.dump(manifest, f, ensure_ascii=False, indent=1)
    modes = sorted({f["mode"] for f in files})
    print(f"清单 {len(files)} 文件 / {len(dels)} 删除 modes={modes} "
          f"tree={manifest['steps'][0]['tree'][:8]} "
          f"head={g('rev-parse', '--short', branch)}")


if __name__ == "__main__":
    main()
