#!/usr/bin/env bash
# manifest_preview.py 的负控：每一种「清单被改坏了」都必须真的红。
# 做法：拷一份真清单，改一处，跑预演闸，比对预期报错。
# 一条不红就等于那条断言是纸面的 —— 预演闸全绿反而更危险，因为它会给出假的安心。
#
# 用法：bash tools/qa/manifest_preview_negctl.sh <manifest.json>
# 退出码：0 全部按预期红；1 有哪条没红或红了别的错。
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

# 拷一份清单，按 $1 的 python 片段改，然后要求报错里出现 $2
expect_fail() {
  local name="$1" expect="$2" snippet="$3" extra="${4:-}"
  cp "$M" "$TMP/m.json"
  if ! python3 - "$TMP/m.json" "$snippet" >"$TMP/tamper.log" 2>&1 <<'PY'
import json, sys
p, code = sys.argv[1], sys.argv[2]
m = json.load(open(p, encoding="utf-8"))
exec(code, {"m": m, "json": json})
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

echo "----"
echo "负控 $PASS pass / $FAIL fail"
[ "$FAIL" -eq 0 ]
