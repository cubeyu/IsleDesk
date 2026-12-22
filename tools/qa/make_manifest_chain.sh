#!/usr/bin/env bash
# make_manifest.py 的多步链自检：现造一条两步链，生成清单，再逐条把清单改坏。
#
# 为什么要有这一份：第一百批给预演闸加了「base_tree 必须串成链」和「第 i>0 步的删除核
# 上一棵树」，但那条链一直只在 manifest_preview_negctl.sh 里手造（那份脚本自己拼 JSON）。
# 生成器出不了多步，链断言就永远没在真清单上走过。第一百零一批让生成器能出多步，
# 自检跟着补上 —— 造链、生成、预演、三种改坏法，全在一个脚本里跑完，不碰真远端。
#
# 用法：bash tools/qa/make_manifest_chain.sh
# 基线：默认 origin/main（不在就 HEAD）。要指定就 CHAIN_BASE=<sha 或分支>。
# 退出码：0 全过；1 有断言不过。
set -u

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TMP=$(mktemp -d)
WT="$TMP/wt"
TAG="$$"
BR1="probe-chain-a-$TAG"
BR2="probe-chain-b-$TAG"
PASS=0
FAIL=0

ok() { PASS=$((PASS + 1)); printf 'ok    %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'FAIL  %s\n' "$1"; }

cleanup() {
  git -C "$ROOT" worktree remove --force "$WT" >/dev/null 2>&1
  git -C "$ROOT" branch -D "$BR1" "$BR2" >/dev/null 2>&1
  git -C "$ROOT" worktree prune >/dev/null 2>&1
  rm -rf "$TMP"
}
trap cleanup EXIT

BASE=${CHAIN_BASE:-}
if [ -z "$BASE" ]; then
  if git -C "$ROOT" rev-parse --verify -q origin/main >/dev/null; then
    BASE=$(git -C "$ROOT" rev-parse origin/main)
  else
    BASE=$(git -C "$ROOT" rev-parse HEAD)
  fi
fi
BASE=$(git -C "$ROOT" rev-parse "$BASE") || { echo "基线解不开：$BASE"; exit 1; }
printf '基线 %s\n' "${BASE:0:8}"

# ---- 造链：第一步加一个文件，第二步删掉它并加另一个 ----------------
# 第二步的删除只在「第一步写出的那棵树」里成立 —— 拿 base 当底稿会立刻红。
git -C "$ROOT" worktree add -q --detach "$WT" "$BASE" || { echo "worktree 加不上"; exit 1; }
if (
  cd "$WT" || exit 1
  git config user.email "qa@isledesk.local"
  git config user.name "qa chain"
  git checkout -q -b "$BR1" &&
    printf 'probe chain step0\n' >docs/probe-chain.md &&
    git add -A && git commit -qm "probe: 第一步加一个文件" &&
    git checkout -q -b "$BR2" &&
    rm docs/probe-chain.md &&
    printf 'probe chain step1\n' >docs/probe-chain-b.md &&
    git add -A && git commit -qm "probe: 第二步删掉第一步加的文件"
); then
  ok "两步链造好（$BR1 → $BR2）"
else
  bad "两步链没造出来"
  printf '\n---- %d pass / %d fail ----\n' "$PASS" "$FAIL"
  exit 1
fi

# ---- 生成 ---------------------------------------------------------
M="$TMP/two.json"
if python3 "$ROOT/tools/qa/make_manifest.py" --chain "$BASE" "$M" "$BR1" "$BR2" \
  >"$TMP/gen.log" 2>&1 && grep -q 'steps=2' "$TMP/gen.log"; then
  ok "生成器出 2 步：$(tail -1 "$TMP/gen.log")"
else
  bad "生成器没出 2 步"; sed -n '1,20p' "$TMP/gen.log"
fi

# 断言链本身：第 1 步的 base_tree 必须是第 0 步的 tree。
if python3 - "$M" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
a, b = m["steps"]
assert len(m["steps"]) == 2, m["steps"]
assert b["base_tree"] == a["tree"], (b["base_tree"], a["tree"])
assert a["dels"] == [], a["dels"]
assert [d["path"] for d in b["dels"]] == ["docs/probe-chain.md"], b["dels"]
assert all(s["parents"] == [m["base_main"]] for s in m["steps"]), "parents 应一律写 base_main"
PY
then
  ok "清单结构：第 1 步 base_tree == 第 0 步 tree"
else
  bad "清单结构不对"
fi

# ---- 预演闸：带删除，得靠 --allow-dels 放行 ------------------------
OUT="$TMP/prev.log"
python3 "$ROOT/tools/qa/manifest_preview.py" "$M" >"$OUT" 2>&1
RC=$?
if [ "$RC" -eq 1 ] && grep -q 'apply-merges.ps1 还没写过 dels' "$OUT"; then
  ok "带删除默认不放行（rc=1，点名 apply-merges.ps1）"
else
  bad "带删除应当默认判红，实得 rc=$RC"; tail -3 "$OUT"
fi

python3 "$ROOT/tools/qa/manifest_preview.py" "$M" --allow-dels >"$OUT" 2>&1
RC=$?
if [ "$RC" -eq 0 ] &&
  grep -q '树 2 步复算一致' "$OUT" &&
  [ "$(grep -c '落树复算' "$OUT")" -eq 2 ]; then
  ok "预演过：$(grep '^OK' "$OUT")"
else
  bad "预演没过多步清单，实得 rc=$RC"; tail -4 "$OUT"
fi

# ---- 三种改坏法：各自必须红在点上 ----------------------------------
# $1 名字  $2 期望片段  $3 改法（python 片段，m 是清单对象）
expect_fail() {
  local name=$1 want=$2 mut=$3
  local f="$TMP/$name.json"
  if ! python3 - "$M" "$f" "$mut" <<'PY'
import copy, json, sys
m = json.load(open(sys.argv[1]))
m = copy.deepcopy(m)
exec(sys.argv[3])
json.dump(m, open(sys.argv[2], "w"), ensure_ascii=False, indent=1)
PY
  then
    bad "$name：清单没改成"; return
  fi
  python3 "$ROOT/tools/qa/manifest_preview.py" "$f" --allow-dels >"$TMP/$name.log" 2>&1
  local rc=$?
  if [ "$rc" -eq 1 ] && grep -qF "$want" "$TMP/$name.log"; then
    ok "$name → 红在「$want」"
  else
    bad "$name 应当红在「$want」，实得 rc=$rc"; grep -E '^(FAIL|OK)' "$TMP/$name.log" | head -2
  fi
}

expect_fail chain '必须串成链' \
  'm["steps"][1]["base_tree"] = m["steps"][0]["base_tree"]'
expect_fail ghost '上一步写出的树里没有这个文件' \
  'm["steps"][1]["dels"][0]["path"] = "docs/根本没这个.md"'
expect_fail badsha '上一步写出的树里的不是这个内容' \
  'm["steps"][1]["dels"][0]["sha"] = "f" * 40'

# ---- 生成器自己的护栏：顺序反了要拒，不能打出一份自洽但错的清单 ------
python3 "$ROOT/tools/qa/make_manifest.py" --chain "$BASE" "$TMP/rev.json" "$BR2" "$BR1" \
  >"$TMP/rev.log" 2>&1
RC=$?
if [ "$RC" -eq 1 ] && grep -q '不是第 0 步' "$TMP/rev.log"; then
  ok "倒序被拒：$(cat "$TMP/rev.log")"
else
  bad "倒序应当被拒，实得 rc=$RC"; cat "$TMP/rev.log"
fi

# ---- 老调法（单步）不得受这次改动影响 ------------------------------
python3 "$ROOT/tools/qa/make_manifest.py" "$BR1" "$BASE" "$TMP/one.json" >"$TMP/one.log" 2>&1
RC=$?
if [ "$RC" -eq 0 ] && grep -q 'steps=1' "$TMP/one.log"; then
  python3 "$ROOT/tools/qa/manifest_preview.py" "$TMP/one.json" >"$TMP/one-prev.log" 2>&1 && \
    ok "单步老调法照旧：$(grep '^OK' "$TMP/one-prev.log")" || bad "单步清单预演没过"
else
  bad "单步老调法坏了，rc=$RC"; sed -n '1,10p' "$TMP/one.log"
fi

printf '\n---- %d pass / %d fail ----\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
