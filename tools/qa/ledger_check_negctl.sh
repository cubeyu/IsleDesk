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

# 表头那个 N 从文档现取 —— 负控里写死 48，等合并数变了这套负控自己就变成纸面的。
N="$(sed -n 's/^### 已合并（\([0-9][0-9]*\)）.*/\1/p' "$ROOT/docs/进度.md" | head -1)"
[ -n "$N" ] || { echo "FAIL 读不到表头 N"; exit 1; }
echo "（当前表头 N=$N；负控按 N 与 N-1 构造，不写死）"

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

# $1 用例名  —— 「改坏了」改成「换一种同样合法的写法」，必须仍然全绿
expect_pass() {
  local name="$1"
  local out rc
  out="$(python3 "$TMP/r/tools/qa/ledger_check.py" --root "$TMP/r" 2>&1)"
  rc=$?
  if [ "$rc" -eq 0 ]; then
    echo "ok    正控「$name」→ rc=0"
    PASS=$((PASS + 1))
  else
    echo "FAIL  正控「$name」被判漂移 —— 新写法没被认，闸比文档还紧"
    printf '%s\n' "$out" | sed 's/^/        /'
    FAIL=$((FAIL + 1))
  fi
}

# 把「待开」表里第一行 `已合入 main（PR #N）` 的状态列换成 $1，用来测「提交 <sha>」写法。
# 不写死行号：合并数一变、行号就漂，负控自己会变成纸面的。
rewrite_status() {
  python3 - "$TMP/r/docs/进度.md" "$1" <<'PY'
import re, sys
p, new = sys.argv[1], sys.argv[2]
lines = open(p, encoding="utf-8").read().split("\n")
hit = 0
for i, l in enumerate(lines):
    if "已合入 main（PR #" in l and l.startswith("| "):
        cells = re.split(r"(?<!\\)\|", l)
        if len(cells) == 7:
            cells[5] = " " + new + " "
            lines[i] = "|".join(cells)
            hit += 1
            break
assert hit == 1, hit
open(p, "w", encoding="utf-8").write("\n".join(lines))
PY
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
python3 - "$TMP/r/docs/进度.md" "$N" <<'PY'
import sys, re
p, n = sys.argv[1], int(sys.argv[2])
s = open(p, encoding="utf-8").read()
s = re.sub(r"### 已合并（%d）" % n, "### 已合并（%d）" % (n - 1), s, count=1)
open(p, "w", encoding="utf-8").write(s)
PY
expect_fail "表头 $N→$((N-1))" "§4 表头写 $((N-1)) 条，表内实际 $N 行数据"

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
python3 - "$TMP/r/docs/进度.md" "$N" <<'PY'
import sys, re
p, n = sys.argv[1], int(sys.argv[2])
s = open(p, encoding="utf-8").read()
s = s.replace("### 已合并（%d）" % n, "### 已合并（%d）" % (n - 1), 1)
s = re.sub(r"\*\*\*{0,4}%d\*{0,4}\*{0,4}（2026-12-19 复核" % n,
           "****%d****（2026-12-19 复核" % (n - 1), s, count=1)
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
echo "== 负控 6：分支已合进 main 却在待开表里留着「待推」（§1 又说进行中：无）=="
prepare
python3 - "$TMP/r/docs/进度.md" <<'PY'
import sys, re
p = sys.argv[1]
s = open(p, encoding="utf-8").read()
# 按行头认第 18 行，不按状态串认 —— 状态串在文档别处也会出现（§3 引用它），
# 按子串替换会改错地方，负控 6 与 8 就这样一起变成纸面的。
lines = s.split("\n")
hit = 0
for i, l in enumerate(lines):
    if l.startswith("| 18 | refactor/bench-views |"):
        cells = re.split(r"(?<!\\)\|", l)
        assert cells[5].strip().startswith("已合入 main（PR #45）"), cells[5]
        cells[5] = " 待推 "
        lines[i] = "|".join(cells)
        hit += 1
assert hit == 1, hit
# 这条负控要复现的是「§1 说没有进行中、表里却还挂着待推」。§1 长什么样随轮次变：可能没有
# 「进行中」这一行（缺行 = 没在推），也可能真有一批在推。两种都得能造出这个场景，所以这里
# **主动把 §1 改成「进行中：无」**——第一百五十四批之前它靠「文档里本来就没有进行中行」蒙对，
# 那一批真在推时它直接变绿（脚本当场判「这条断言是纸面的」）。
forced = 0
for i, l in enumerate(lines):
    if l.startswith("| **进行中**"):
        lines[i] = "| **进行中**：无 | 无 | — |"
        forced += 1
assert forced <= 1, forced
s = "\n".join(lines)
open(p, "w", encoding="utf-8").write(s)
PY
expect_fail "18 行改回待推" "行挂着「待推」：#18"

echo
echo "== 负控 7：待开表状态写成不认的词（已完成）=="
prepare
python3 - "$TMP/r/docs/进度.md" <<'PY'
import sys, re
p = sys.argv[1]
lines = open(p, encoding="utf-8").read().split("\n")
for i, l in enumerate(lines):
    if l.startswith("| 18 | refactor/bench-views |"):
        cells = re.split(r"(?<!\\)\|", l)
        cells[5] = " 已完成 "
        lines[i] = "|".join(cells)
open(p, "w", encoding="utf-8").write("\n".join(lines))
PY
expect_fail "状态写已完成" "状态既不是 待做 / 待推"

echo
echo "== 负控 8：待开表状态声称一个不存在的 PR #99 =="
prepare
python3 - "$TMP/r/docs/进度.md" <<'PY'
import sys, re
p = sys.argv[1]
lines = open(p, encoding="utf-8").read().split("\n")
hit = 0
for i, l in enumerate(lines):
    if l.startswith("| 18 | refactor/bench-views |"):
        cells = re.split(r"(?<!\\)\|", l)
        cells[5] = " 已合入 main（PR #99） "
        lines[i] = "|".join(cells)
        hit += 1
assert hit == 1, hit
open(p, "w", encoding="utf-8").write("\n".join(lines))
PY
expect_fail "状态写 PR #99" "状态里声称的 PR 不在 已合并 表内：[99]"

echo
echo "== 负控 9：待开表某行单元格里塞未转义竖线（表格被拆成 6 列）=="
prepare
python3 - "$TMP/r/docs/进度.md" <<'PY'
import sys, re
p = sys.argv[1]
lines = open(p, encoding="utf-8").read().split("\n")
hit = 0
for i, l in enumerate(lines):
    if l.startswith("| 18 | refactor/bench-views |"):
        cells = re.split(r"(?<!\\)\|", l)
        assert len(cells) == 7, len(cells)          # 先证明动手前这一行是好的
        cells[3] = cells[3] + " | 多塞一列"
        lines[i] = "|".join(cells)
        hit += 1
assert hit == 1, hit
open(p, "w", encoding="utf-8").write("\n".join(lines))
PY
expect_fail "模块列塞竖线" "不是 5 列"

echo
echo "== 负控 10：§7 变更记录里塞未转义竖线（这张只增不改的表最容易悄悄错列）=="
prepare
python3 - "$TMP/r/docs/进度.md" <<'PY'
import sys, re
p = sys.argv[1]
lines = open(p, encoding="utf-8").read().split("\n")
hit = 0
for i, l in enumerate(lines):
    if re.match(r"^\| \d{4}-\d{2}-\d{2} \|", l):
        cells = re.split(r"(?<!\\)\|", l)
        assert len(cells) == 6, len(cells)   # 先证明动手前这一行是好的
        cells[2] = cells[2] + " | 多塞一列"
        lines[i] = "|".join(cells)
        hit += 1
        break
assert hit == 1, hit
open(p, "w", encoding="utf-8").write("\n".join(lines))
PY
expect_fail "§7 塞竖线" "§7「变更记录」表有行不是 4 列"

echo
echo "== 负控 11：变更记录追加到文末（不在 §7 里）＝ 第 2079–2085 行真实发生过 =="
prepare
python3 - "$TMP/r/docs/进度.md" <<'PY'
import sys
p = sys.argv[1]
s = open(p, encoding="utf-8").read().rstrip("\n")
s += "\n| 2026-12-19 | **临时行**：追加到文末 | — | — |\n"
open(p, "w", encoding="utf-8").write(s)
PY
expect_fail "追加到文末" "行以日期开头的表行"

echo
echo "== 负控 12：§1 两行粘成一行（第三十七批真实发生过）＝ 列数错位但数字仍自洽 =="
prepare
python3 - "$TMP/r/docs/进度.md" <<'FIXPY'
import sys
p = sys.argv[1]
lines = open(p, encoding="utf-8").read().split("\n")
hit = 0
for i, l in enumerate(lines):
    if l.startswith("| 已关闭未合并"):
        assert len(l.split(" | ")) == 3, len(l.split(" | "))   # 动手前必须是好的
        lines[i - 1] = lines[i - 1] + l
        del lines[i]
        hit += 1
        break
assert hit == 1, hit
open(p, "w", encoding="utf-8").write("\n".join(lines))
FIXPY
expect_fail "§1 两行粘成一行" "§1「当前状态快照」表有行不是 3 列"

echo
echo "== 正控 13：状态写「已合入 main（提交 <sha>）」（无 PR、直接一次提交推上 main 的批次）=="
prepare
rewrite_status "已合入 main（提交 6b1afb0c）"
expect_pass "提交 sha 写法"

echo
echo "== 负控 14：「提交 <sha>」里写的不是 sha =="
prepare
rewrite_status "已合入 main（提交 未定）"
expect_fail "提交 sha 写非十六进制" "状态既不是 待做 / 待推"

echo
echo "== 正控 15：§1 写了「进行中：某一批」时，待开表里留一行「待推」是合法的 =="
prepare
python3 - "$TMP/r/docs/进度.md" <<'PY2'
import sys, re
p = sys.argv[1]
s = open(p, encoding="utf-8").read()
lines = s.split("\n")
hit = 0
for i, l in enumerate(lines):
    if l.startswith("| 18 | refactor/bench-views |"):
        cells = re.split(r"(?<!\\)\|", l)
        cells[5] = " 待推 "
        lines[i] = "|".join(cells)
        hit += 1
assert hit == 1, hit
s = "\n".join(lines)
# §1 缺这一行就插一行（这份文档 2026-12-24 起那一行叫「刚结案」，没有「进行中」）
if not re.search(r"^\| \*\*进行中\*\*", s, flags=re.M):
    s = re.sub(
        r"^(\| \*\*刚结案\*\*)",
        r"| **进行中**：第一百五十二批（正控构造） | 说明 | 依据 |\n\1",
        s, count=1, flags=re.M,
    )
else:
    s = re.sub(r"^\| \*\*进行中\*\*[^\n]*$",
               "| **进行中**：第一百五十二批（正控构造） | 说明 | 依据 |",
               s, count=1, flags=re.M)
open(p, "w", encoding="utf-8").write(s)
PY2
expect_pass "进行中写了名字 + 表里留一行待推"

echo
echo "---- $PASS pass / $FAIL fail ----"
[ "$FAIL" -eq 0 ]
