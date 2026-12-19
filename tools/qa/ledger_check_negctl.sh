#!/usr/bin/env bash
# ledger_check.py 的负控：每一种「改坏了」都必须真的红。
# 做法：把仓库根的必要文件拷到临时目录，改一处，跑校验，比对预期报错。
# 一条不红就等于那条断言是纸面的。
set -u

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
PASS=0
FAIL=0

prepare() {
  rm -rf "$TMP/r"
  mkdir -p "$TMP/r/docs" "$TMP/r/tools/qa" "$TMP/r/.github/workflows"
  cp "$ROOT/docs/进度.md" "$TMP/r/docs/"
  cp "$ROOT/Cargo.toml" "$TMP/r/"
  cp "$ROOT/CHANGELOG.md" "$TMP/r/"
  cp "$ROOT/.github/workflows/ci.yml" "$TMP/r/.github/workflows/"
  cp "$ROOT/tools/package.ps1" "$TMP/r/tools/"
  cp "$ROOT/tools/qa/ledger_check.py" "$TMP/r/tools/qa/"
}

# $1 用例名  $2 预期出现在输出里的片段
expect_fail() {
  local name="$1" want="$2"
  local out rc
  out="$(python3 "$TMP/r/tools/qa/ledger_check.py" --root "$TMP/r" 2>&1)"
  rc=$?
  if [ "$rc" -eq 0 ]; then
    echo "FAIL  负控「$name」竟然全绿 —— 这条断言是纸面的"
    FAIL=$((FAIL + 1))
    return
  fi
  if printf '%s' "$out" | grep -qF -- "$want"; then
    echo "ok    负控「$name」→ rc=$rc，红在「$want」"
    PASS=$((PASS + 1))
  else
    echo "FAIL  负控「$name」红了但报错不是那句话（期望含「$want」）"
    printf '%s\n' "$out" | sed 's/^/        /'
    FAIL=$((FAIL + 1))
  fi
}

echo "== 正例：真实文档应当全绿 =="
out="$(python3 "$ROOT/tools/qa/ledger_check.py" --root "$ROOT" 2>&1)"
if [ $? -eq 0 ]; then
  echo "ok    正例全绿"
  printf '%s\n' "$out" | sed 's/^/        /'
  PASS=$((PASS + 1))
else
  echo "FAIL  正例就红了（真文档已经漂移，先修文档）"
  printf '%s\n' "$out" | sed 's/^/        /'
  FAIL=$((FAIL + 1))
fi

echo
echo "== 负控 1：表头数字改小（只改表头不改表）＝ 这次真实发生过的错 =="
prepare
python3 - "$TMP/r/docs/进度.md" <<'PY'
import sys, re
p = sys.argv[1]
s = open(p, encoding="utf-8").read()
s = re.sub(r"### 已合并（48）", "### 已合并（47）", s, count=1)
open(p, "w", encoding="utf-8").write(s)
PY
expect_fail "表头 48→47" "§4 表头写 47 条，表内实际 48 行数据"

echo
echo "== 负控 2：编号重复（表内把某行编号改成和上一行一样）=="
prepare
python3 - "$TMP/r/docs/进度.md" <<'PY'
import sys
p = sys.argv[1]
lines = open(p, encoding="utf-8").read().split("\n")
start = next(i for i, l in enumerate(lines) if l.startswith("### 已合并（"))
row = next(i for i in range(start, len(lines)) if lines[i].startswith("| 42 |"))
lines[row] = lines[row].replace("| 42 |", "| 41 |", 1)
open(p, "w", encoding="utf-8").write("\n".join(lines))
PY
expect_fail "编号 42→41" "§4「已合并」表编号有重复：[41]"

echo
echo "== 负控 3：版本三处只改一处 =="
prepare
python3 - "$TMP/r/tools/package.ps1" <<'PY'
import sys
p = sys.argv[1]
s = open(p, encoding="utf-8").read().replace("[string]$Version = '0.0.6'", "[string]$Version = '0.0.5'")
open(p, "w", encoding="utf-8").write(s)
PY
expect_fail "package.ps1 0.0.5" "版本三处不一致"

echo
echo "== 负控 4：§3 声称合并了某个 PR，§4 表里把它删掉（计数同步改，只留幽灵引用）=="
prepare
python3 - "$TMP/r/docs/进度.md" <<'PY'
import sys, re
p = sys.argv[1]
s = open(p, encoding="utf-8").read()
s = s.replace("### 已合并（48）", "### 已合并（47）", 1)
s = re.sub(r"\*\*\*{0,4}48\*{0,4}\*{0,4}（2026-12-19 复核", "****47****（2026-12-19 复核", s, count=1)
lines = s.split("\n")
lines = [l for l in lines if not l.startswith("| 20 |")]
open(p, "w", encoding="utf-8").write("\n".join(lines))
PY
expect_fail "删掉 #20 行" "§4 表里没有这些编号：[20]"

echo
echo "== 负控 5：CHANGELOG 首版与 Cargo.toml 不一致 =="
prepare
python3 - "$TMP/r/CHANGELOG.md" <<'PY'
import sys, re
p = sys.argv[1]
s = open(p, encoding="utf-8").read()
s = re.sub(r"\|\s*\*\*0\.0\.6\*\*\s*\|", "| **0.0.4** |", s, count=1)
open(p, "w", encoding="utf-8").write(s)
PY
expect_fail "CHANGELOG 首版 0.0.4" "CHANGELOG 台账首版 0.0.4"

echo
echo "---- $PASS pass / $FAIL fail ----"
[ "$FAIL" -eq 0 ]
