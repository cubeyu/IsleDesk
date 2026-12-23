#!/usr/bin/env bash
# screen_smoke.sh 的负控：拿假 exe 把五种坏法喂进去，看它是不是都判红。
#
# 为什么要有这一份：screen_smoke.sh 正常只看到一种输出（非 Windows 的 rc=2 三行）。
# 只有一种样本的断言无法证明它真在核东西 —— 把断言删掉它照样绿。这里给假 exe，
# 逐条造出「退出码不对」「首行不对」「行数不对」「措辞互换」「正确」五种情况。
#
# 用法：bash tools/qa/screen_smoke_negctl.sh
# 退出码：0 全过；1 有断言不过。
set -u

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

pass=0
fail=0
ok() { pass=$((pass + 1)); printf 'ok    %s\n' "$1"; }
bad() { fail=$((fail + 1)); printf 'FAIL  %s\n' "$1"; }

# 造一个假 verify-rig：$1 名字，$2 退出码，$3 输出（printf 的 %s，可带换行）
mk() {
  local name=$1 rc=$2 body=$3
  local p="$TMP/$name/verify-rig"
  mkdir -p "$TMP/$name"
  {
    echo '#!/usr/bin/env bash'
    printf 'cat <<"FAKE_EOF"\n%s\nFAKE_EOF\n' "$body"
    printf 'exit %s\n' "$rc"
  } >"$p"
  chmod +x "$p"
  printf '%s' "$p"
}

# 跑一次，$1 假 exe，看整体是否判红（期望红）或判绿
expect() {
  local want=$1 exe=$2 label=$3
  local log="$TMP/out.txt"
  bash "$ROOT/tools/qa/screen_smoke.sh" -Exe "$exe" >"$log" 2>&1
  local rc=$?
  if [ "$want" = red ]; then
    if [ "$rc" -ne 0 ]; then ok "$label 判红"; else bad "$label 应判红，实际 RC=0"; fi
  else
    if [ "$rc" -eq 0 ]; then ok "$label 判绿"; else bad "$label 应判绿，实际 RC=$rc"; fi
  fi
}

GOOD=$'没取到屏矩形\n原因：非 Windows 目标：取不到屏矩形，要校验就手给 `--screen`\n影响：`script` / `drill` 会退回只按非负校验；要校验就手给 `--screen`'

expect green "$(mk good 2 "$GOOD")" '正确的三行 + rc=2'

expect red "$(mk rc0 0 "$GOOD")" 'rc=0 却报没取到'

expect red "$(mk firstline 2 $'屏 0,0,1920,1080\n原因：非 Windows\n影响：x')" '首行写了矩形'

expect red "$(mk twolines 2 $'没取到屏矩形\n原因：非 Windows')" '只有两行'

expect red "$(mk swap 2 $'没取到屏矩形\n来源：主屏\n影响：x')" '与「来源：」措辞互换'

expect red "$(mk noexit 2 $'没取到屏矩形\n原因：非 Windows\n口径：随它去')" '第三行没给退路'

# 不存在的 exe：要判红，并说清是先没构建
missing() {
  local log="$TMP/miss.txt"
  bash "$ROOT/tools/qa/screen_smoke.sh" -Exe "$TMP/nope/verify-rig" >"$log" 2>&1
  local rc=$?
  if [ "$rc" -ne 0 ] && grep -q 'cargo build -p verify-rig' "$log"; then
    ok '缺 exe 时判红并提示先构建'
  else
    bad "缺 exe 时 RC=$rc，提示行 $(grep -c 'cargo build' "$log") 条"
  fi
}
missing

printf '\n---- %s pass / %s fail ----\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
