#!/usr/bin/env bash
# verify-rig script 的报错层 Linux 冒烟：越界文案要带着前缀、边名、像素与退路出门。
#
# 为什么要有这一份：第一百一十六批把「岛矩形出屏」的文案改成点名到边
# （「右边超出 160 px（改 --rect，或者换 --screen）」），但那条文案只在 Rust 单测里
# 验过 —— 单测直接调 generate_within / resolve，压根不经过 main.rs。中间还夹着
# script_cli 的 `生成失败：{e}` 包装与 `return 2`。包装层哪天被改成只打 e、或者退出码
# 从 2 挪到 3，单测照旧全绿，人看到的是另一句话、脚本侧拿到的是另一个码。
# 这一份钉的就是那层：退出码、前缀、边名、像素、两条退路、以及「别把停车点出屏
# 说成岛矩形出屏」。
#
# 用法：bash tools/qa/script_err_smoke.sh [-Exe <verify-rig 路径>]
#   -Exe 缺省 target/debug/verify-rig（相对仓库根）。给别的路径是为了负控。
# 退出码：0 全过；1 有断言不过。
set -u

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
EXE="$ROOT/target/debug/verify-rig"
while [ $# -gt 0 ]; do
  case "$1" in
    -Exe|--exe) EXE=${2:-}; shift 2 ;;
    -h|--help) sed -n '2,16p' "$0"; exit 0 ;;
    *) printf '不认识的参数：%s\n' "$1" >&2; exit 1 ;;
  esac
done

pass=0
fail=0
ok() { pass=$((pass + 1)); printf 'ok    %s\n' "$1"; }
bad() { fail=$((fail + 1)); printf 'FAIL  %s\n' "$1"; }

if [ ! -x "$EXE" ]; then
  printf '失败：找不到可执行的 verify-rig：%s\n' "$EXE" >&2
  printf '先跑 cargo build -p verify-rig（cargo test 不更新 bin）。\n' >&2
  exit 1
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

# 跑一次并回显，结果落 $TMP/<name>.out / .err
run() {
  local name=$1
  shift
  "$EXE" "$@" >"$TMP/$name.out" 2>"$TMP/$name.err"
  local rc=$?
  eval "RC_$name=$rc"
  printf '\n[%s] 退出码 %s\n' "$name" "$rc"
  sed 's/^/  out| /' "$TMP/$name.out"
  sed 's/^/  err| /' "$TMP/$name.err"
}

# 断言某文件含某串
has() {
  local file=$1 want=$2 label=$3
  if grep -qF -- "$want" "$file"; then ok "$label"; else bad "$label —— 没找到「$want」"; fi
}

# 断言某文件不含某串
hasnt() {
  local file=$1 want=$2 label=$3
  if grep -qF -- "$want" "$file"; then bad "$label —— 不该出现「$want」"; else ok "$label"; fi
}

# 断言退出码
rc_is() {
  local got=$1 want=$2 label=$3
  if [ "$got" -eq "$want" ]; then ok "$label"; else bad "$label —— 期望 $want，实际 $got"; fi
}

# ---- A 越右缘：岛矩形出屏 ----
run a script --rect 2368,0,192,36 --screen 0,0,2400,1440 --segs expand
rc_is "$RC_a" 2 '越右缘退 2'
lines=$(wc -l <"$TMP/a.err" | tr -d ' ')
if [ "$lines" -eq 1 ]; then ok '越界说明恰 1 行'; else bad "越界说明应恰 1 行，实际 $lines"; fi
case "$(sed -n 1p "$TMP/a.err")" in
  '生成失败：'*) ok '越界说明带「生成失败：」前缀' ;;
  *) bad "越界说明应以「生成失败：」开头，实际「$(sed -n 1p "$TMP/a.err")」" ;;
esac
has "$TMP/a.err" '右边超出 160 px' '点名右边与像素（160 px）'
has "$TMP/a.err" '--rect' '给了退路 --rect'
has "$TMP/a.err" '--screen' '给了退路 --screen'
if [ -s "$TMP/a.out" ]; then bad '越界时 stdout 不该有脚本'; else ok '越界时 stdout 空'; fi

# ---- B 左 + 上同时越界：两条边都要点名，顺序固定左右上下 ----
run b script --rect=-20,-20,192,36 --screen 0,0,2560,1440 --segs expand
rc_is "$RC_b" 2 '左上越界退 2'
has "$TMP/b.err" '左边超出 20 px' '点名左边与像素'
has "$TMP/b.err" '上边超出 20 px' '点名上边与像素'
lb=$(grep -bo '左边超出' "$TMP/b.err" | head -1 | cut -d: -f1)
ub=$(grep -bo '上边超出' "$TMP/b.err" | head -1 | cut -d: -f1)
if [ -n "$lb" ] && [ -n "$ub" ] && [ "$lb" -lt "$ub" ]; then
  ok '两条边顺序为左前上后'
else
  bad "两条边顺序应左前上后（左@$lb 上@$ub）"
fi

# ---- C 贴右缘：合法，且摘要要写明「已校验」而不是沉默 ----
run c script --rect 2368,0,192,36 --screen 0,0,2560,1440 --segs expand --park left
rc_is "$RC_c" 0 '贴右缘（x+w 恰等于屏宽）退 0'
if [ -s "$TMP/c.out" ]; then ok '贴右缘时 stdout 有脚本'; else bad '贴右缘时 stdout 应有脚本'; fi
has "$TMP/c.err" '已在屏 0,0,2560,1440 内校验' '摘要写明已在屏内校验'

# ---- D 停车点出屏：不许说成岛矩形出屏（两套消息各管各的） ----
run d script --rect 2368,0,192,36 --screen 0,0,2560,1440 --segs expand --park right
rc_is "$RC_d" 2 '右停车点出屏退 2'
has "$TMP/d.err" '停车点' '点名是停车点'
hasnt "$TMP/d.err" '岛矩形' '没把停车点出屏说成岛矩形出屏'

# ---- E 缺 --rect：仍走用法分支，别被新增校验抢走 ----
run e script --screen 0,0,2560,1440
rc_is "$RC_e" 9 '缺 --rect 仍退 9'

# ---- F drill 那一层：另一句前缀、同一个退出码、且不许留半份证据 ----
# drill 是第二条入口（真机「一键演练」走它），错在生成阶段时前缀是「现场生成脚本失败：」。
# 两句前缀不许并成一句 —— 报表里分不清是「脚本单独跑挂了」还是「演练前生成就挂了」。
mkdir -p "$TMP/evf"
run f drill --hover-log "$TMP/none.log" --rect 2368,0,192,36 --screen 0,0,2400,1440 \
  --segs expand --evidence-dir "$TMP/evf" --period 25
rc_is "$RC_f" 2 'drill 越界也退 2'
case "$(sed -n 1p "$TMP/f.err")" in
  '现场生成脚本失败：'*) ok 'drill 用自己的前缀「现场生成脚本失败：」' ;;
  *) bad "drill 首行前缀不对，实际「$(sed -n 1p "$TMP/f.err")」" ;;
esac
has "$TMP/f.err" '右边超出 160 px' 'drill 那层也点名右边与像素'
has "$TMP/f.err" '--rect' 'drill 那层也给了退路'
if [ -z "$(ls -A "$TMP/evf")" ]; then ok 'drill 越界时证据目录空（不留半份产物）'; else bad "drill 越界却写了：$(ls -A "$TMP/evf" | tr '\n' ' ')"; fi

# ---- G drill 贴边：越界校验要放行，走到「这一台不是 Windows」才算过 ----
# 这一条只在 Linux 上有意义：贴边样本在 Windows 上会真的去动光标，不适合放进 CI 的 Windows 侧。
mkdir -p "$TMP/evg"
run g drill --hover-log "$TMP/none.log" --rect 2368,0,192,36 --screen 0,0,2560,1440 \
  --segs expand --park left --evidence-dir "$TMP/evg" --period 25
hasnt "$TMP/g.err" '边超出' 'drill 贴边样本没报越界'
has "$TMP/g.out" '已在屏 0,0,2560,1440 内校验' 'drill 贴边时摘要写明已校验'
has "$TMP/g.err" '不是 Windows' 'drill 贴边后停在「不是 Windows」而不是别的错'
if [ "$(ls -A "$TMP/evg")" = 'script.txt' ]; then ok 'drill 贴边只留 script.txt'; else bad "drill 贴边产物应为只有 script.txt，实际 $(ls -A "$TMP/evg" | tr '\n' ' ')"; fi

printf '\n---- %s pass / %s fail ----\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
