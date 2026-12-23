#!/usr/bin/env bash
# script_err_smoke.sh 的负控：拿一个会认参数、也会故意走偏的假 exe，逐条喂坏样子。
#
# 为什么要有这一份：script_err_smoke.sh 在正常样本上只看到「对的输出」。一条断言如果
# 从来没见过「错的输出」，它到底在核什么就没被证明 —— 把断言整段删掉它照样全绿。
# 这里用一个假 verify-rig（按参数分派、按 $FAKE_ERR_MODE 走偏）造出十三种坏法：
# 退出码归零、丢了前缀、退回旧文案、少了退路、多打一行、贴边样本变红、
# 贴边样本不打脚本、摘要不写「已校验」、把停车点出屏说成岛矩形出屏、
# drill 那层借了 script 的前缀、drill 越界还留了半份证据、drill 贴边摘要不写已校验。
#
# 用法：bash tools/qa/script_err_smoke_negctl.sh
# 退出码：0 全过；1 有断言不过。
set -u

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

pass=0
fail=0
ok() { pass=$((pass + 1)); printf 'ok    %s\n' "$1"; }
bad() { fail=$((fail + 1)); printf 'FAIL  %s\n' "$1"; }

# 假 verify-rig：场景按参数认，走偏方式按 $FAKE_ERR_MODE
STUB="$TMP/verify-rig"
cat >"$STUB" <<'STUB_EOF'
#!/usr/bin/env bash
mode=${FAKE_ERR_MODE:-good}
all="$*"
rc=0
out=''
err=''

# ---- drill 那条入口 ----
if [ "${1:-}" = drill ]; then
  dir=''
  prev=''
  for a in "$@"; do
    if [ "$prev" = "--evidence-dir" ]; then dir=$a; fi
    prev=$a
  done
  case "$all" in
    *"0,0,2400,1440"*)
      # 生成阶段就挂：一句前缀 + 一个码，且不许留半份证据
      err='现场生成脚本失败：岛矩形 2368,0,192,36 不在屏幕 0,0,2400,1440 内：右边超出 160 px（改 --rect，或者换 --screen）'
      case "$mode" in
        drillprefix) err=${err#现场生成脚本失败：} ; err="生成失败：$err" ;;
        drilldirty) if [ -n "$dir" ]; then printf 'stub' >"$dir/script.txt"; fi ;;
      esac
      rc=2
      ;;
    *)
      # 贴边通过越界校验，停在「不是 Windows」；只留 script.txt
      out='现场生成脚本：1 段 / 停车侧 left (x=2128)（已在屏 0,0,2560,1440 内校验）'
      err='这一台不是 Windows：没有 SetCursorPos，演练跑不了。'
      case "$mode" in
        drillcalib) out='现场生成脚本：1 段 / 停车侧 left (x=2128)' ;;
      esac
      if [ -n "$dir" ]; then printf 'stub' >"$dir/script.txt"; fi
      rc=2
      ;;
  esac
  if [ -n "$out" ]; then printf '%s\n' "$out"; fi
  if [ -n "$err" ]; then printf '%s\n' "$err" >&2; fi
  exit "$rc"
fi

# ---- script 那条入口 ----
case "$all" in
  *"0,0,2400,1440"*)
    rc=2
    err='生成失败：岛矩形 2368,0,192,36 不在屏幕 0,0,2400,1440 内：右边超出 160 px（改 --rect，或者换 --screen）'
    ;;
  *"-20,-20,192,36"*)
    rc=2
    err='生成失败：岛矩形 -20,-20,192,36 不在屏幕 0,0,2560,1440 内：左边超出 20 px、上边超出 20 px（改 --rect，或者换 --screen）'
    ;;
  *"--park right"*)
    rc=2
    err='生成失败：右边停车点 x=2800 在屏幕外（屏 0…2560）：换 left 再跑，或者把岛挪回来'
    ;;
  *"--park left"*)
    rc=0
    out='seg=expand	base=1000	t=0	x=2128	y=18'
    err='1 段 / 停车侧 left (x=2128)（已在屏 0,0,2560,1440 内校验）'
    ;;
  *)
    rc=9
    err='用法：verify-rig script --rect <x,y,w,h>'
    ;;
esac
case "$mode" in
  good) ;;
  rc0) rc=0 ;;
  noprefix) err=${err#生成失败：} ;;
  noedge) err='生成失败：岛矩形 2368,0,192,36 不在屏幕 0,0,2400,1440 内：坐标本身就不对（改 --rect，或者换 --screen）' ;;
  noretreat) err='生成失败：岛矩形 2368,0,192,36 不在屏幕 0,0,2400,1440 内：右边超出 160 px' ;;
  twoline) err="$err
（第二行：把摘要顺手也打到 stderr）" ;;
  cexit) if [ "$rc" -eq 0 ]; then rc=2; fi ;;
  cnostdout) out='' ;;
  cnocalib) err='1 段 / 停车侧 left (x=2128)' ;;
  parkasrect) err='生成失败：岛矩形 2368,0,192,36 不在屏幕 0,0,2400,1440 内：右边停车点超出' ;;
esac
if [ -n "$out" ]; then printf '%s\n' "$out"; fi
if [ -n "$err" ]; then printf '%s\n' "$err" >&2; fi
exit "$rc"
STUB_EOF
chmod +x "$STUB"

# 跑一次冒烟，看整体判红还是判绿
expect() {
  local want=$1 mode=$2 label=$3
  local log="$TMP/out-$mode.txt"
  FAKE_ERR_MODE=$mode bash "$ROOT/tools/qa/script_err_smoke.sh" -Exe "$STUB" >"$log" 2>&1
  local rc=$?
  if [ "$want" = red ]; then
    if [ "$rc" -ne 0 ]; then ok "$label 判红"; else bad "$label 应判红，实际 RC=0"; fi
  else
    if [ "$rc" -eq 0 ]; then ok "$label 判绿"; else bad "$label 应判绿，实际 RC=$rc"; fi
  fi
}

expect green good '正确的七个样本'
expect red rc0 '越界样本退出码归零'
expect red noprefix '丢了「生成失败：」前缀'
expect red noedge '退回旧文案（不点名边与像素）'
expect red noretreat '没给 --rect / --screen 退路'
expect red twoline '越界说明多打一行'
expect red cexit '贴边样本被误判红'
expect red cnostdout '贴边样本 stdout 空'
expect red cnocalib '摘要不写「已在屏 … 内校验」'
expect red parkasrect '把停车点出屏说成岛矩形出屏'
expect red drillprefix 'drill 那层借了 script 的前缀'
expect red drilldirty 'drill 越界还留了半份证据'
expect red drillcalib 'drill 贴边摘要不写「已校验」'

# 不存在的 exe：要判红，并说清是先没构建
miss() {
  local log="$TMP/miss.txt"
  bash "$ROOT/tools/qa/script_err_smoke.sh" -Exe "$TMP/nope/verify-rig" >"$log" 2>&1
  local rc=$?
  if [ "$rc" -ne 0 ] && grep -q 'cargo build -p verify-rig' "$log"; then
    ok '缺 exe 时判红并提示先构建'
  else
    bad "缺 exe 时 RC=$rc，提示行 $(grep -c 'cargo build' "$log") 条"
  fi
}
miss

printf '\n---- %s pass / %s fail ----\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
