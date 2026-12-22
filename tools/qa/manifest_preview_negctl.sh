#!/usr/bin/env bash
# manifest_preview.py 的负控：每一种「清单被改坏了」都必须真的红。
# 做法：拷一份真清单，改一处，跑预演闸，比对预期报错。
# 一条不红就等于那条断言是纸面的 —— 预演闸全绿反而更危险，因为它会给出假的安心。
#
# 前 12 条都不带 --gate：它们验的是「清单被改坏了」。第 13 条反着来 ——
# 清单自洽（sha 与树都对），但内容编译不过，验的是「门禁真红了会不会被当成绿」。
# 那一步要是静默返 0，前面 12 条全过也照样能把没编译过的字节推上去。
#
# 第 14、15 条也带 --gate，验的是另外一件事：msvc 两步跑不了时的判红名义。
# 一条说「目标未装」，一条说「没有 rustup」。这两种情况下门禁都不许静默跳过 ——
# 也不许换成别的名义判红（原先「缺 rustup」会抛成「清单文件读不到」rc 2）。
#
# 第 16–20 条验的是「清单表达删除」这一支（第九十六批补）：
#   16 清单说删、但目标树里还留着它（清单自己打架）
#   17 删一个 base 里没有的路径（清单看的是另一棵 base）
#   18 删的东西 base 里内容不是它（生成清单之后那个文件又改过）
#   19 同一路径既写又删
#   20 带删除的清单默认不放行（apply-merges.ps1 还没写过 dels）
# 第 21 条是正向：真删一条、树也对，必须绿 —— 否则「删除表达」永远红，等于没做。
# 这几条都要 --allow-dels，所以 16–19 的 extra 都带它，20 特意不带。
#
# 第 22–25 条验的是门禁五步自己的判红分支（第九十八批补）：
#   22 只有 test 红时，判红名单里必须正好是 test
#   23 五步全红时五个名字都得在（中途 break 会漏）
#   24 argv 逐字对（`-- -D warnings` 这类早晚被人改掉的参数有据可查）
#   25 根本没有 cargo 时必须报「gate(缺 cargo)」，不许报成「清单文件读不到」
# 前三条是第 13 条盖不住的：13 只证明「红了会返 4」，没证明红的是哪一步、跑了哪几次。
#
# 第 27–30 条验的是多步清单里第 1 步起的删除（第一百批补）：
#   27 正向：第 0 步加一个文件、第 1 步把它删掉，必须绿
#   28 删一个上一步树里没有的路径（且声明树不变）—— 修前静默判绿
#   29 删的是上一步那一份、sha 写的不是它 —— 修前也静默判绿
#   30 base_tree 没串成链（第 1 步说自己叠在根树上）
# 16–21 覆盖的只是第 0 步：底稿是 base_main，本机一定有。第 1 步的底稿要等落树才存在，
# 所以那一路的删除原先只核形状 —— 上面前两种改坏法都能拿到 rc=0。

# 用法：bash tools/qa/manifest_preview_negctl.sh <manifest.json>
# 退出码：0 全部按预期红（或预期的绿）；1 有哪条没红或红了别的错。
# 第 13 条：热 target 约 20–30 s，冷 target 3–5 min。用 NEGCTL_TARGET_DIR 指定
# CARGO_TARGET_DIR（默认 $ROOT/../_chain/target-preview）。
set -u

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
M="${1:-}"
[ -n "$M" ] && [ -f "$M" ] || { echo "用法：$0 <manifest.json>"; exit 1; }
M="$(cd "$(dirname "$M")" && pwd)/$(basename "$M")"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
PASS=0
FAIL=0

GATE="$ROOT/tools/qa/manifest_preview.py"

# 基线必须全绿，否则后面的「红」可能是同一处老毛病，负控就白做了
if ! python3 "$GATE" "$M" >"$TMP/base.log" 2>&1; then
  echo "FAIL 基线清单本身就不过："
  sed 's/^/    /' "$TMP/base.log"
  exit 1
fi
echo "（基线绿：$(tail -1 "$TMP/base.log")）"

BASE="$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["base_main"])' "$M")"
PREV="$(git -C "$ROOT" rev-parse "$BASE~1" 2>/dev/null || true)"
[ -n "$PREV" ] || { echo "FAIL 本地没有 $BASE~1，--base 那条负控没法造"; exit 1; }

# 拷一份清单，按 $1 的 python 片段改，然后要求报错里出现 $2。
# 源文件默认是传进来的那份真清单；第 27–30 条要改另一份手工造的两步清单，改 $SRC。
SRC="$M"
expect_fail() {
  local name="$1" expect="$2" snippet="$3" extra="${4:-}"
  cp "$SRC" "$TMP/m.json"
  if ! python3 - "$TMP/m.json" "$snippet" >"$TMP/tamper.log" 2>&1 <<'PY'
import json, os, sys
p, code = sys.argv[1], sys.argv[2]
m = json.load(open(p, encoding="utf-8"))
exec(code, {"m": m, "json": json, "os": os})
json.dump(m, open(p, "w", encoding="utf-8"), ensure_ascii=False, indent=1)
PY
  then
    echo "FAIL [$name] 改清单那一步就失败了"; sed 's/^/    /' "$TMP/tamper.log"
    FAIL=$((FAIL + 1)); return
  fi
  # shellcheck disable=SC2086
  python3 "$GATE" "$TMP/m.json" $extra >"$TMP/run.log" 2>&1
  local rc=$?
  if [ "$rc" -eq 0 ]; then
    echo "FAIL [$name] 该红没红（rc=0）"; sed 's/^/    /' "$TMP/run.log" | head -6
    FAIL=$((FAIL + 1)); return
  fi
  if ! grep -qF -- "$expect" "$TMP/run.log"; then
    echo "FAIL [$name] 红了但报的不是这条（rc=$rc，找「$expect」）"
    sed 's/^/    /' "$TMP/run.log" | head -6
    FAIL=$((FAIL + 1)); return
  fi
  PASS=$((PASS + 1))
  echo "pass [$name] rc=$rc $(grep -m1 -o "FAIL .*" "$TMP/run.log" | cut -c1-72)"
}

# 1. 内容改一个字节：b64 与 sha 对不上
expect_fail "b64 改一字节" "sha 对不上" '
f = m["steps"][0]["files"][0]
b = f["b64"]
f["b64"] = ("A" if b[0] != "A" else "B") + b[1:]
'

# 2. 目标树被换掉：落树复算必须发现
expect_fail "tree 换成别的值" "落树复算" '
s = m["steps"][0]
s["tree"] = m["base_main"]  # 任意一个认得、但不是这棵树的 sha
'

# 3. base 本地没有：先拦住，不要往下走
expect_fail "base 认不得" "base 认不得" '
s = m["steps"][0]
fake = "0" * 40
m["base_main"] = fake
s["parents"] = [fake]
'

# 4. base 的树与清单不符：说明清单是在另一个 main 头上生成的
expect_fail "base_tree 对不上" "base 树对不上" '
m["steps"][0]["base_tree"] = m["base_main"]
'

# 5. 少一个文件条目：那一路在 base 里还留着旧内容，所以报的是「不符」
#    （真「缺」见第 12 条：被 .gitignore 吞掉的那种）
expect_fail "少一个文件条目" "不符 " '
m["steps"][0]["files"].pop()
'

# 6. mode 不在白名单：真出现过把 100755 写成 100644 的坑
expect_fail "mode 不在白名单" "mode 不在白名单" '
m["steps"][0]["files"][0]["mode"] = "100777"
'

# 7. 同一个 path 出现两次
expect_fail "path 重复" "path 重复" '
fs = m["steps"][0]["files"]
fs.append(dict(fs[0]))
'

# 8. 空 steps
expect_fail "steps 为空" "steps 为空" '
m["steps"] = []
'

# 9. path 带点段（能写到 worktree 外面去）
expect_fail "path 带点段" "点段" '
m["steps"][0]["files"][0]["path"] = "../escape.txt"
'

# 10. b64 不是 base64
expect_fail "b64 不是 base64" "b64 解码失败" '
m["steps"][0]["files"][0]["b64"] = "!!!"
'

# 11. --base 与清单不一致：清单是在另一个 main 头上生成的
cp "$M" "$TMP/m.json"
python3 "$GATE" "$TMP/m.json" --base "$PREV" >"$TMP/run.log" 2>&1
if [ $? -ne 0 ] && grep -qF "另一个 main 头上生成" "$TMP/run.log"; then
  PASS=$((PASS + 1)); echo "pass [--base 不一致] $(grep -m1 -o 'FAIL .*' "$TMP/run.log" | cut -c1-72)"
else
  FAIL=$((FAIL + 1)); echo "FAIL [--base 不一致] 没按预期红"; sed 's/^/    /' "$TMP/run.log" | head -6
fi

# 12. 文件路径被 .gitignore 吞掉：git add -A 会静默跳过，树里就没有这个文件。
#     这条是真会发生的：往清单里放一份 *.log 或者 target/ 下的路径，远端 tree 会少一个文件，
#     而 POST /git/trees 不会报错。
expect_fail ".gitignore 吞掉文件" "清单列了但预演树里没有" '
fs = m["steps"][0]["files"]
f = dict(fs[0])
f["path"] = "notes.log"
fs.append(f)
'

# 13. gate 自己红了：清单完全自洽（b64、sha、落树复算都对），但里头那段字节编译不过。
#     前 12 条都不带 --gate，所以「fmt/clippy/test/msvc 红了以后预演闸还返 0」这件事
#     一次没被负控覆盖过 —— 而它的后果恰恰最重：清单一致，于是 OK 一路念到底。
#     造法：从 base 树里挑一个被编译的 lib.rs，追加一行没闭合的括号，重算 blob sha
#     与目标树，让清单自身仍然成立。
BROKEN="$(git -C "$ROOT" -c core.quotepath=false ls-tree -r "$BASE" | grep -m1 -E '	crates/[^/]+/src/lib\.rs$' || true)"
BROKEN_PATH="$(printf '%s' "$BROKEN" | awk -F'\t' '{print $2}')"
BROKEN_MODE="$(printf '%s' "$BROKEN" | awk '{print $1}')"

if [ -z "$BROKEN_PATH" ] || [ "$BROKEN_MODE" != "100644" ]; then
  FAIL=$((FAIL + 1))
  echo "FAIL [gate 红] base 树里挑不出 crates/*/src/lib.rs（或 mode 不是 100644），这条没法造"
else
  GTARGET="${NEGCTL_TARGET_DIR:-$ROOT/../_chain/target-preview}"
  mkdir -p "$GTARGET" 2>/dev/null || true

  if python3 - "$ROOT" "$BASE" "$BROKEN_PATH" "$TMP/mg.json" >"$TMP/mkgate.log" 2>&1 <<'PY'
import base64, hashlib, json, pathlib, shutil, subprocess, sys, tempfile
repo, base, rel, out = sys.argv[1:5]

def g(*a, cwd=repo):
    p = subprocess.run(["git", "-C", cwd, *a], capture_output=True, text=True)
    if p.returncode != 0:
        raise SystemExit(f"git {' '.join(a[:2])} rc={p.returncode}: {p.stderr.strip()[:200]}")
    return p.stdout.strip()

base_tree = g("rev-parse", base + "^{tree}")
wt = tempfile.mkdtemp(prefix="negctl-gate-")
shutil.rmtree(wt)
g("worktree", "add", "--detach", wt, base)
p = pathlib.Path(wt) / rel
raw = p.read_bytes() + b"\nfn broken(  {\n"     # 括号不闭合：fmt 与编译都过不去
p.write_bytes(raw)
g("add", "-A", cwd=wt)
tree = g("write-tree", cwd=wt)
g("worktree", "remove", "--force", wt)
g("worktree", "prune")
sha = hashlib.sha1(b"blob %d\0" % len(raw) + raw).hexdigest()
m = {"repo": "cubeyu/IsleDesk", "base_main": base, "steps": [{
    "parents": [base], "message": "negctl: gate 红",
    "base_tree": base_tree, "tree": tree,
    "files": [{"path": rel, "mode": "100644", "sha": sha,
               "b64": base64.b64encode(raw).decode()}]}]}
pathlib.Path(out).write_text(json.dumps(m, ensure_ascii=False, indent=1), encoding="utf-8")
print(f"  {rel} 追加一行没闭合的括号；tree {tree[:8]} / sha {sha[:8]}")
PY
  then
    # 先不带 --gate 跑一遍：必须绿。这样后面那个 4 只可能来自门禁，
    # 不是清单自己坏了 —— 否则这条「gate 红」的负控会和前 12 条混成一件事。
    python3 "$GATE" "$TMP/mg.json" >"$TMP/gplain.log" 2>&1
    prc=$?
    if [ "$prc" -ne 0 ]; then
      FAIL=$((FAIL + 1))
      echo "FAIL [gate 红] 不带 --gate 时清单就不自洽（rc=$prc），红不是门禁给的"
      sed 's/^/    /' "$TMP/gplain.log" | head -6
    else
      python3 "$GATE" "$TMP/mg.json" --gate --target-dir "$GTARGET" >"$TMP/grun.log" 2>&1
      rc=$?
      if [ "$rc" -eq 4 ] && grep -qF "gate 红" "$TMP/grun.log"; then
        PASS=$((PASS + 1))
        echo "pass [gate 红] rc=4 $(grep -m1 -o 'FAIL .*' "$TMP/grun.log" | cut -c1-96)"
      else
        FAIL=$((FAIL + 1))
        echo "FAIL [gate 红] 该 rc=4 且点名 gate 红，实际 rc=$rc"
        sed 's/^/    /' "$TMP/grun.log" | head -8
      fi
    fi
  else
    FAIL=$((FAIL + 1))
    echo "FAIL [gate 红] 造清单那一步就失败了"
    sed 's/^/    /' "$TMP/mkgate.log"
  fi
fi

# 假 HOME 的造法：门禁 prepend 的是 $HOME/.cargo/bin，那份目录里的 rustup / cargo
# 就是五步会用的那一套。$1 目录，$2 rustup 报的已装目标（空=不放 rustup），
# $3 放不放 cargo（1/0）。cargo 垫片照 FAKE_CARGO_FAIL 决定红哪一步，
# 每次 argv 都追加到 FAKE_CARGO_LOG —— 这样门禁的五条红分支不用真编译就能走到。
fake_home() {
  local dir="$1" targets="${2:-}" with_cargo="${3:-1}"
  mkdir -p "$dir/.cargo/bin"
  if [ -n "$targets" ]; then
    printf '#!/bin/sh\nif [ "$1" = target ] && [ "$2" = list ]; then echo %s; exit 0; fi\nexit 0\n' \
      "$targets" >"$dir/.cargo/bin/rustup"
    chmod +x "$dir/.cargo/bin/rustup"
  fi
  if [ "$with_cargo" = 1 ]; then
    cat >"$dir/.cargo/bin/cargo" <<'SH'
#!/bin/sh
printf '%s\n' "$*" >> "${FAKE_CARGO_LOG:-/dev/null}"
want="${FAKE_CARGO_FAIL:-}"
[ -z "$want" ] && exit 0
[ "$want" = all ] && exit 101
msvc=no
case " $* " in *" --target x86_64-pc-windows-msvc "*) msvc=yes ;; esac
case "$want" in
  fmt|test)     [ "$1" = "$want" ] && exit 101 ;;
  clippy)       [ "$1" = clippy ] && [ "$msvc" = no ] && exit 101 ;;
  msvc-clippy)  [ "$1" = clippy ] && [ "$msvc" = yes ] && exit 101 ;;
  msvc-check)   [ "$1" = check ] && [ "$msvc" = yes ] && exit 101 ;;
esac
exit 0
SH
    chmod +x "$dir/.cargo/bin/cargo"
  fi
}

# 14. msvc 目标没装：假 HOME 里放一个只报 linux 目标的 rustup。
#     判红名义必须是「msvc(目标未装)」—— 那句提示是给人照抄去装目标的，糊成别的就没用。
#     这条同时守着另一件事：探测与 cargo 五步必须看同一个 rustup（原先探测不看 PATH）。
FAKEA="$TMP/home-nomsvc"
fake_home "$FAKEA" x86_64-unknown-linux-gnu
HOME="$FAKEA" python3 "$GATE" "$M" --gate --target-dir "$TMP/t14" >"$TMP/run.log" 2>&1
rc=$?
if [ "$rc" -eq 4 ] && grep -qF "msvc(目标未装)" "$TMP/run.log"; then
  PASS=$((PASS + 1))
  echo "pass [msvc 目标未装] rc=4 $(grep -m1 -o 'FAIL .*' "$TMP/run.log" | cut -c1-72)"
else
  FAIL=$((FAIL + 1))
  echo "FAIL [msvc 目标未装] 该 rc=4 且点名，实际 rc=$rc"
  sed 's/^/    /' "$TMP/run.log" | head -6
fi

# 15. 根本没有 rustup：假 HOME 的 .cargo/bin 只有 cargo，PATH 里所有 .cargo/bin 都擦掉。
#     原先这里抛 FileNotFoundError，一路穿到 main 的兜底，报成「清单文件读不到」rc 2 ——
#     判红的名义错了，人照着去查清单，其实该去装 rustup。
#     第九十八批补：这份 HOME 现在带 cargo 垫片，好让这条只管「缺 rustup」一件事，
#     「缺 cargo」另有第 25 条。
FAKEB="$TMP/home-norustup"
fake_home "$FAKEB" "" 1
CLEANPATH="$(printf '%s' "${PATH:-}" | tr ':' '\n' | grep -v '\.cargo/bin' | paste -sd: -)"
HOME="$FAKEB" PATH="$CLEANPATH" python3 "$GATE" "$M" --gate --target-dir "$TMP/t15" >"$TMP/run.log" 2>&1
rc=$?
if [ "$rc" -eq 4 ] && grep -qF "msvc(缺 rustup)" "$TMP/run.log" \
   && ! grep -qF "清单文件读不到" "$TMP/run.log"; then
  PASS=$((PASS + 1))
  echo "pass [缺 rustup] rc=4 $(grep -m1 -o 'FAIL .*' "$TMP/run.log" | cut -c1-72)"
else
  FAIL=$((FAIL + 1))
  echo "FAIL [缺 rustup] 该 rc=4 且点名，不许报成「清单文件读不到」，实际 rc=$rc"
  sed 's/^/    /' "$TMP/run.log" | head -6
fi

# ---- 删除表达（第九十六批）----
# 挑一个 base 里真有、且这份清单不碰的文件当「要删的东西」。用 README.md：
# 它不在任何一批的 files 里，删它对树的影响只有那一条删除。
DELROW="$(git -C "$ROOT" -c core.quotepath=false ls-tree -r "$BASE" | grep -m1 -E '	README\.md$' || true)"
DEL_PATH="$(printf '%s' "$DELROW" | awk -F'\t' '{print $2}')"
DEL_MODE="$(printf '%s' "$DELROW" | awk '{print $1}')"
DEL_SHA="$(printf '%s' "$DELROW" | awk '{print $3}')"

if [ -z "$DEL_PATH" ]; then
  FAIL=$((FAIL + 1))
  echo "FAIL [删除表达] base 树里没有 README.md，16–21 没法造"
else
  export DEL_PATH DEL_MODE DEL_SHA

  # 16. 清单说删、目标树里还留着它 —— 清单自己在打架。
  #     后果最隐蔽：推上去删除生效，树却跟清单写的那棵不一样，而预演闸若只按
  #     files 判，这一条根本不会被看。
  expect_fail "清单说删、树里还有" "（清单有，预演树没有）" '
s = m["steps"][0]
s["dels"] = [{"path": os.environ["DEL_PATH"], "mode": os.environ["DEL_MODE"],
              "sha": os.environ["DEL_SHA"]}]
' "--allow-dels"

  # 17. 删一个 base 里没有的路径：清单看的是另一棵 base
  expect_fail "删 base 里没有的" "但 base 树里没有这个文件" '
s = m["steps"][0]
s["dels"] = [{"path": "docs/从来没有过.md", "mode": "100644", "sha": "0" * 40}]
' "--allow-dels"

  # 18. 删的东西 base 里内容不是它：生成清单之后那个文件又改过
  #     （第一百批把两种底稿的措辞统一成「但 base 树里 / 但上一步写出的树里」，
  #      这条的片段随之从「但 base 里」改成「但 base 树里」，判的还是同一件事）
  expect_fail "删的不是那一份" "但 base 树里的不是这个内容" '
s = m["steps"][0]
s["dels"] = [{"path": os.environ["DEL_PATH"], "mode": os.environ["DEL_MODE"],
              "sha": "f" * 40}]
' "--allow-dels"

  # 19. 同一路径既写又删：清单自己在打架的另一种
  expect_fail "既写又删" "既要写又要删" '
s = m["steps"][0]
p = s["files"][0]["path"]
s["dels"] = [{"path": p, "mode": s["files"][0]["mode"], "sha": "a" * 40}]
' "--allow-dels"

  # 20. 带删除的清单默认不放行：apply-merges.ps1 只按 files 建树，
  #     不认 dels 就静默成「什么都没删」—— 这一条特意不带 --allow-dels。
  expect_fail "带删除默认不放行" "还没写过 dels" '
s = m["steps"][0]
s["dels"] = [{"path": os.environ["DEL_PATH"], "mode": os.environ["DEL_MODE"],
              "sha": os.environ["DEL_SHA"]}]
'

  # 21. 正向：真删一条、树也对，必须绿。没有这一条，「删除表达」红得再漂亮
  #     也可能是因为它根本不会绿。
  if python3 - "$ROOT" "$BASE" "$DEL_PATH" "$TMP/mdel.json" >"$TMP/mkdel.log" 2>&1 <<'PY'
import json, pathlib, shutil, subprocess, sys, tempfile
repo, base, rel, out = sys.argv[1:5]

def g(*a, cwd=repo):
    p = subprocess.run(["git", "-C", cwd, *a], capture_output=True, text=True)
    if p.returncode != 0:
        raise SystemExit(f"git {' '.join(a[:2])} rc={p.returncode}: {p.stderr.strip()[:200]}")
    return p.stdout.strip()

base_tree = g("rev-parse", base + "^{tree}")
ent = g("ls-tree", base, "--", rel).split("\t")[0].split(" ")
mode, sha = ent[0], ent[2]
wt = tempfile.mkdtemp(prefix="negctl-del-")
shutil.rmtree(wt)
g("worktree", "add", "--detach", wt, base)
p = pathlib.Path(wt) / rel
p.unlink()
g("add", "-A", cwd=wt)
tree = g("write-tree", cwd=wt)
g("worktree", "remove", "--force", wt)
g("worktree", "prune")
m = {"repo": "cubeyu/IsleDesk", "base_main": base, "steps": [{
    "parents": [base], "message": "negctl: 真删一条",
    "base_tree": base_tree, "tree": tree, "files": [],
    "dels": [{"path": rel, "mode": mode, "sha": sha}]}]}
pathlib.Path(out).write_text(json.dumps(m, ensure_ascii=False, indent=1), encoding="utf-8")
print(f"  {rel} 从 base 删掉；tree {tree[:8]} / 原 blob {sha[:8]}")
PY
  then
    python3 "$GATE" "$TMP/mdel.json" --allow-dels >"$TMP/drun.log" 2>&1
    rc=$?
    if [ "$rc" -eq 0 ] && grep -qF "删 1" "$TMP/drun.log"; then
      PASS=$((PASS + 1))
      echo "pass [正向：真删一条] rc=0 $(tail -1 "$TMP/drun.log" | cut -c1-72)"
    else
      FAIL=$((FAIL + 1))
      echo "FAIL [正向：真删一条] 该绿没绿（rc=$rc）"
      sed 's/^/    /' "$TMP/drun.log" | head -8
    fi
  else
    FAIL=$((FAIL + 1))
    echo "FAIL [正向：真删一条] 造清单那一步就失败了"
    sed 's/^/    /' "$TMP/mkdel.log"
  fi
fi

# ---- 门禁五步的判红分支（第九十八批）----
# 第 13 条只证明「有一步真红了，预演闸会返 4」。它没证明的是：红的那一步会不会被点名、
# 五步是不是真按顺序都跑了、argv 有没有被悄悄改掉（比如少个 `--`、丢个 `-D warnings`）、
# 以及 cargo 根本不在时会报成什么。这四件事每批推送前都经过，但一次没被负控走过。
# 造法：假 HOME 里放一份 cargo 垫片，按 FAKE_CARGO_FAIL 决定红哪一步、把 argv 记下来。
# 垫片不编译，所以这几条是秒级；它们验的是门禁的判红与点名，不是那棵树编不编得过。
FAKEG="$TMP/home-gate"
fake_home "$FAKEG" x86_64-pc-windows-msvc

# 22. 只有 test 红：判红名单里必须正好是 test —— 点名错了，人会去查错的那一步
HOME="$FAKEG" FAKE_CARGO_FAIL=test FAKE_CARGO_LOG="$TMP/g22.log" \
  python3 "$GATE" "$M" --gate --target-dir "$TMP/t22" >"$TMP/run.log" 2>&1
rc=$?
if [ "$rc" -eq 4 ] && grep -qF "gate 红：test" "$TMP/run.log" \
   && grep -qF "gate test rc=101" "$TMP/run.log" && ! grep -q "^OK" "$TMP/run.log"; then
  PASS=$((PASS + 1))
  echo "pass [gate 只 test 红] rc=4 $(grep -m1 -o 'FAIL .*' "$TMP/run.log" | cut -c1-72)"
else
  FAIL=$((FAIL + 1))
  echo "FAIL [gate 只 test 红] 该 rc=4 且只点名 test，实际 rc=$rc"
  sed 's/^/    /' "$TMP/run.log" | head -8
fi

# 23. 五步全红：五个名字都得在。门禁中途 break 的话，后面几步红了也不会有人说
HOME="$FAKEG" FAKE_CARGO_FAIL=all FAKE_CARGO_LOG="$TMP/g23.log" \
  python3 "$GATE" "$M" --gate --target-dir "$TMP/t23" >"$TMP/run.log" 2>&1
rc=$?
if [ "$rc" -eq 4 ] \
   && grep -qF "gate 红：fmt, clippy, test, msvc-clippy, msvc-check" "$TMP/run.log"; then
  PASS=$((PASS + 1))
  echo "pass [gate 五步全红] rc=4 五个名字都在"
else
  FAIL=$((FAIL + 1))
  echo "FAIL [gate 五步全红] 该 rc=4 且五个名字都在，实际 rc=$rc"
  sed 's/^/    /' "$TMP/run.log" | head -10
fi

# 24. argv 逐字对：垫片全绿，把五次调用原样记下来。
#     将来有人把 `-- -D warnings` 或 `--all-targets` 改掉/挪走，这一步会红；
#     没有它，门禁「跑了什么」只有 run_gate 自己那一份说法。
cat >"$TMP/argv.want" <<'WANT'
fmt --all -- --check
clippy --workspace --all-targets -- -D warnings
test --workspace
clippy --target x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings
check --target x86_64-pc-windows-msvc --workspace --all-targets
WANT
HOME="$FAKEG" FAKE_CARGO_LOG="$TMP/g24.log" \
  python3 "$GATE" "$M" --gate --target-dir "$TMP/t24" >"$TMP/run.log" 2>&1
rc=$?
if [ "$rc" -eq 0 ] && grep -qF "五步 gate 全绿" "$TMP/run.log" \
   && diff -u "$TMP/argv.want" "$TMP/g24.log" >"$TMP/g24.diff" 2>&1; then
  PASS=$((PASS + 1))
  echo "pass [gate argv 逐字] rc=0 五次调用与计划一致"
else
  FAIL=$((FAIL + 1))
  echo "FAIL [gate argv 逐字] 该 rc=0 且五次 argv 一致，实际 rc=$rc"
  sed 's/^/    /' "$TMP/run.log" | head -6
  sed 's/^/    /' "$TMP/g24.diff" | head -12
fi

# 25. 根本没有 cargo：判红名义必须是「gate(缺 cargo)」。
#     原先这里是 FileNotFoundError 穿到兜底，报「清单文件读不到：[Errno 2] … 'cargo'」rc 2 ——
#     清单是对的，那句话却让人去查清单。跟第 15 条是同一类错，只差在缺的是哪个工具。
FAKEC="$TMP/home-nocargo"
fake_home "$FAKEC" x86_64-pc-windows-msvc 0
HOME="$FAKEC" PATH="$CLEANPATH" python3 "$GATE" "$M" --gate --target-dir "$TMP/t25" >"$TMP/run.log" 2>&1
rc=$?
if [ "$rc" -eq 4 ] && grep -qF "gate(缺 cargo)" "$TMP/run.log" \
   && ! grep -qF "清单文件读不到" "$TMP/run.log"; then
  PASS=$((PASS + 1))
  echo "pass [缺 cargo] rc=4 $(grep -m1 -o 'FAIL .*' "$TMP/run.log" | cut -c1-72)"
else
  FAIL=$((FAIL + 1))
  echo "FAIL [缺 cargo] 该 rc=4 且点名「gate(缺 cargo)」，不许报成「清单文件读不到」，实际 rc=$rc"
  sed 's/^/    /' "$TMP/run.log" | head -8
fi

# 26. 只有 msvc-check 红：判红名单里必须正好是 msvc-check。
#     这条单挑出来，是因为 22（test）与 23（全红）都区分不出「宿主那步」与「msvc 那步」——
#     垫片按 `--target` 分派、门禁按两个名字记，两边只要有一边糊了，这条就红。
HOME="$FAKEG" FAKE_CARGO_FAIL=msvc-check FAKE_CARGO_LOG="$TMP/g26.log" \
  python3 "$GATE" "$M" --gate --target-dir "$TMP/t26" >"$TMP/run.log" 2>&1
rc=$?
if [ "$rc" -eq 4 ] && grep -qF "gate 红：msvc-check" "$TMP/run.log" \
   && grep -qF "gate clippy rc=0" "$TMP/run.log"; then
  PASS=$((PASS + 1))
  echo "pass [gate 只 msvc-check 红] rc=4 $(grep -m1 -o 'FAIL .*' "$TMP/run.log" | cut -c1-72)"
else
  FAIL=$((FAIL + 1))
  echo "FAIL [gate 只 msvc-check 红] 该 rc=4 且只点名 msvc-check，实际 rc=$rc"
  sed 's/^/    /' "$TMP/run.log" | head -10
fi

# ---- 多步清单里第 1 步起的删除（第一百批）----
# 造一份两步清单：第 0 步加一个文件、第 1 步把它删掉，最终树回到 base。
# 删的是「只有第 0 步树里才有」的东西 —— 如果谁把第 1 步的底稿接到 base_main 上，
# 第 27 条立刻红，所以它同时守着「核的是哪棵树」这件事。
if python3 - "$ROOT" "$BASE" "$TMP/two.json" >"$TMP/mktwo.log" 2>&1 <<'PY'
import base64, hashlib, json, pathlib, shutil, subprocess, sys, tempfile
repo, base, out = sys.argv[1:4]

def g(*a, cwd=repo):
    p = subprocess.run(["git", "-c", "core.quotepath=false", "-C", cwd, *a],
                       capture_output=True, text=True)
    if p.returncode != 0:
        raise SystemExit(f"git {' '.join(a[:2])} rc={p.returncode}: {p.stderr.strip()[:200]}")
    return p.stdout.strip()

base_tree = g("rev-parse", base + "^{tree}")
rel, raw = "tools/qa/two-step-probe.txt", b"two-step\n"
wt = tempfile.mkdtemp(prefix="negctl-two-")
shutil.rmtree(wt)
g("worktree", "add", "--detach", wt, base)
p = pathlib.Path(wt) / rel
p.parent.mkdir(parents=True, exist_ok=True)
p.write_bytes(raw)
g("add", "-A", cwd=wt)
tree0 = g("write-tree", cwd=wt)
p.unlink()
g("add", "-A", cwd=wt)
tree1 = g("write-tree", cwd=wt)
g("worktree", "remove", "--force", wt)
g("worktree", "prune")
sha = hashlib.sha1(b"blob %d\0" % len(raw) + raw).hexdigest()
if tree1 != base_tree:
    raise SystemExit(f"删回原样后树应当等于 base 树，实际 {tree1[:8]} ≠ {base_tree[:8]}")
m = {"repo": "cubeyu/IsleDesk", "base_main": base, "steps": [
    {"parents": [base], "message": "negctl: 两步 / 第 0 步加一个文件",
     "base_tree": base_tree, "tree": tree0,
     "files": [{"path": rel, "mode": "100644", "sha": sha,
                "b64": base64.b64encode(raw).decode()}]},
    {"parents": [base], "message": "negctl: 两步 / 第 1 步把它删掉",
     "base_tree": tree0, "tree": tree1, "files": [],
     "dels": [{"path": rel, "mode": "100644", "sha": sha}]}]}
pathlib.Path(out).write_text(json.dumps(m, ensure_ascii=False, indent=1), encoding="utf-8")
print(f"  {rel}：第 0 步加、第 1 步删；tree {tree0[:8]} → {tree1[:8]} / blob {sha[:8]}")
PY
then
  # 27. 正向：两步删自己刚加的文件，必须绿。删的东西只在第 0 步的树里才有 ——
  #     底稿若错接到 base_main，这一条就会红成「base 树里没有这个文件」。
  python3 "$GATE" "$TMP/two.json" --allow-dels >"$TMP/tworun.log" 2>&1
  rc=$?
  if [ "$rc" -eq 0 ] && grep -qF "树 2 步复算一致" "$TMP/tworun.log" \
     && grep -qF "step 1 落树复算" "$TMP/tworun.log"; then
    PASS=$((PASS + 1))
    echo "pass [正向：两步删自己刚加的] rc=0 $(tail -1 "$TMP/tworun.log" | cut -c1-72)"
  else
    FAIL=$((FAIL + 1))
    echo "FAIL [正向：两步删自己刚加的] 该绿没绿（rc=$rc）"
    sed 's/^/    /' "$TMP/tworun.log" | head -8
  fi

  SRC="$TMP/two.json"

  # 28. 第 1 步删一个上一步树里没有的路径，同时声明树没变 —— 修前是纯静默：
  #     unlink 见不到文件就跳过，「树里还在吗」也答得上（本来就不在），
  #     落树复算比的是最终整棵树，正好等于清单写的那棵，于是 rc=0。
  expect_fail "两步：删上一步没有的" "上一步写出的树里没有这个文件" '
s1 = m["steps"][1]
s1["dels"] = [{"path": "docs/上一步树里没有.md", "mode": "100644", "sha": "0" * 40}]
s1["tree"] = m["steps"][0]["tree"]
' "--allow-dels"

  # 29. 删的确实是上一步那一份，但 sha 写的不是它：修前删除照样落上，树也对，rc=0。
  expect_fail "两步：删的不是那一份" "上一步写出的树里的不是这个内容" '
m["steps"][1]["dels"][0]["sha"] = "f" * 40
' "--allow-dels"

  # 30. 第 1 步说自己叠在根树上（没串成链）：删除的底稿就不是它要叠的那棵树。
  expect_fail "两步：链断了" "必须串成链" '
s1 = m["steps"][1]
s1["base_tree"] = m["steps"][0]["base_tree"]
s1["tree"] = m["steps"][0]["base_tree"]
' "--allow-dels"

  SRC="$M"
else
  FAIL=$((FAIL + 1))
  echo "FAIL [多步删除] 造两步清单那一步就失败了"
  sed 's/^/    /' "$TMP/mktwo.log"
fi

echo "----"
echo "负控 $PASS pass / $FAIL fail"
[ "$FAIL" -eq 0 ]