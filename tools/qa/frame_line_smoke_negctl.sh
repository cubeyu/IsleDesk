#!/usr/bin/env bash
# `frame_line_smoke.sh` 自己的负控：一个只会说谎的假 exe，逼它把每种谎都判红。
#
# 为什么要有：冒烟脚本挂在 CI 上，没人看它跑出几个 ok。若它自己的断言写歪了（比如把
# 「不许有」写成「必须有」），真缺陷进来时它照样 24 pass。这里逐个造坏法，每种都必须红。
#
# 用法：bash tools/qa/frame_line_smoke_negctl.sh
set -u

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
SMOKE="$ROOT/tools/qa/frame_line_smoke.sh"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); echo "ok    $*"; }
no() { FAIL=$((FAIL + 1)); echo "FAIL  $*"; }

if [ ! -f "$SMOKE" ]; then
  echo "FAIL 找不到被测脚本：$SMOKE"
  exit 1
fi

# 假 exe：`script` 那一步照常写个文件（夹具要成功，否则每个模式都红在夹具上，
# 分不清是冒烟坏了还是假 exe 坏了）；`drill` 那一步按 $FAKE_FRAME_MODE 说谎。
cat >"$TMP/fake" <<'FAKE_EOF'
#!/usr/bin/env bash
set -u
mode="${FAKE_FRAME_MODE:-good}"
# 参数表：找 --out / --evidence-dir / --rect 的值
val() {
  local key="$1"
  shift
  while [ $# -gt 0 ]; do
    if [ "$1" = "$key" ]; then shift; echo "${1:-}"; return; fi
    case "$1" in
      "$key"=*) echo "${1#*=}"; return ;;
    esac
    shift
  done
}
if [ "${1:-}" = "script" ]; then
  out=$(val --out "$@")
  [ -n "$out" ] && printf 'T0=864 +0 move\n' >"$out"
  exit 0
fi
if [ "${1:-}" != "drill" ]; then
  echo "fake: 不认识子命令 ${1:-}" >&2
  exit 1
fi
ev=$(val --evidence-dir "$@")
script=$(val --script "$@")
screen=$(val --screen "$@")
rect=$(val --rect "$@")

# 越界样本要按真程序那样失败：岛矩形 x+w 超出屏宽、或 y+h 超出屏高。
# 假 exe 若在这里偷懒一律成功，绿分支就会多出两条红，负控本身就不成立。
outside=0
if [ -n "$screen" ] && [ -n "$rect" ]; then
  IFS=',' read -r rx ry rw rh <<<"$rect"
  IFS=',' read -r sx sy sw sh <<<"$screen"
  if [ $((rx + rw)) -gt $((sx + sw)) ] || [ $((ry + rh)) -gt $((sy + sh)) ]; then
    outside=1
  fi
fi

# 成功那一趟真程序会把脚本正文落进证据目录；`good` 照做，否则「目录建了没」这层无从谈起。
mkev() {
  [ -n "$ev" ] || return 0
  mkdir -p "$ev" && printf 'T0=864 +0 move\n' >"$ev/script.txt"
}

frame_given='坐标框架：现场生成，已给屏幕 0,0,2560,1440：停车点按屏校验过（在屏外就报错，不夹取坐标）'
frame_missing='坐标框架：现场生成，没给 `--screen`，自动取屏也取不到（非 Windows 目标）：停车点只按非负校验（给 `--screen` 才能拦住）'
frame_hand='坐标框架：人手写脚本：视作自带坐标，未做屏内校验'
nowin='这一台不是 Windows：没有 SetCursorPos，演练跑不了。'

pick() {
  if [ -n "$script" ]; then echo "$frame_hand"; else
    if [ -n "$screen" ]; then echo "$frame_given"; else echo "$frame_missing"; fi
  fi
}

case "$mode" in
  good)
    echo "见证文件读不了：当作没有见证" >&2
    if [ "$outside" = 1 ]; then
      echo "现场生成脚本失败：岛矩形 $rect 不在屏幕 $screen 内：右边超出 160 px" >&2
      exit 2
    fi
    echo "$(pick)" >&2
    echo "$nowin" >&2
    mkev
    ;;
  noframe)
    echo "见证文件读不了：当作没有见证" >&2
    echo "$nowin" >&2
    ;;
  twoframe)
    echo "$(pick)" >&2
    echo "$(pick)" >&2
    echo "$nowin" >&2
    ;;
  givenforauto)
    echo "$frame_given" >&2
    echo "$nowin" >&2
    ;;
  calimissing)
    echo "$frame_missing 停车点按屏校验过" >&2
    echo "$nowin" >&2
    ;;
  framefailure)
    echo "$frame_given" >&2
    echo "现场生成脚本失败：岛矩形 2368,0,192,36 不在屏幕 0,0,2400,1440 内：右边超出 160 px" >&2
    ;;
  nohint)
    echo '坐标框架：现场生成，没给 `--screen`，自动取屏也取不到（非 Windows 目标）：停车点只按非负校验' >&2
    echo "$nowin" >&2
    ;;
  sametext)
    echo "$frame_given" >&2
    echo "$nowin" >&2
    ;;
  order)
    echo "$nowin" >&2
    echo "$(pick)" >&2
    ;;
  cexit)
    echo "$(pick)" >&2
    echo "$nowin" >&2
    if [ -n "$script" ]; then exit 3; fi
    ;;
  noev)
    # 只有「越界了还建目录」这一处走偏：其余照 good，否则红行会被别的断言抢走。
    if [ "$outside" = 1 ]; then
      echo "现场生成脚本失败：岛矩形 $rect 不在屏幕 $screen 内：右边超出 160 px" >&2
      mkev
      exit 2
    fi
    echo "$(pick)" >&2
    echo "$nowin" >&2
    mkev
    ;;
  evdirty)
    echo "$(pick)" >&2
    echo "$nowin" >&2
    [ -n "$ev" ] && { mkdir -p "$ev"; printf 'x' >"$ev/junk.txt"; }
    ;;
  *)
    echo "fake: 不认识的模式 $mode" >&2
    exit 1
    ;;
esac
# 越界样本（montage：--rect 2368 与 2400 宽的屏）在 framefailure 之外也要走失败：
# good 模式下按真实程序那样判 —— 但假 exe 不算几何，只在 framefailure 里造。
exit 2
FAKE_EOF
# 冒烟脚本先查 `-x`：不 chmod，每个模式都会红在「找不到可执行的 verify-rig」上，
# 而那条红谁也拦不住 —— 负控会假装全过。
chmod +x "$TMP/fake"

run_smoke() {
  local out="$TMP/last.out"
  bash "$SMOKE" -Exe "$TMP/fake" >"$out" 2>&1
  return $?
}

expect_green() {
  local mode="$1"
  if FAKE_FRAME_MODE="$mode" run_smoke; then
    ok "假 exe「$mode」→ 绿"
  else
    no "假 exe「$mode」本该绿，却判红了：$(tail -3 "$TMP/last.out" | tr '\n' ' ')"
  fi
}

# $2 是必须出现在输出里的红行片段：只判「红了」不够，得红在预期那条上。
expect_red() {
  local mode="$1" needle="$2"
  if FAKE_FRAME_MODE="$mode" run_smoke; then
    no "假 exe「$mode」本该判红，却一路绿"
    return
  fi
  if [ -n "$needle" ] && ! grep -qF -- "$needle" "$TMP/last.out"; then
    no "假 exe「$mode」红了，但不是红在「$needle」：$(grep -F 'FAIL' "$TMP/last.out" | head -2 | tr '\n' ' ')"
    return
  fi
  ok "假 exe「$mode」→ 红在「$needle」"
}

expect_green good
expect_red noframe 'A 只有一句坐标框架'
expect_red twoframe 'A 只有一句坐标框架'
expect_red givenforauto 'B 不许写成显式给屏'
expect_red calimissing 'B 不许写成按屏校验过'
expect_red framefailure 'D 失败了就不许报坐标框架'
expect_red nohint 'B 给了补校验的退路'
expect_red sametext 'C 不许写成按屏校验过'
expect_red order 'F 顺序不对'
expect_red cexit 'C 非 Windows 上仍退 2'
expect_red noev 'D 越界时证据目录必须空'
expect_red evdirty 'D 越界时证据目录必须空'

# 缺 exe：不许静悄悄绿
if bash "$SMOKE" -Exe "$TMP/not-there" >"$TMP/miss.out" 2>&1; then
  no "缺 exe 时本该判红，却绿了"
else
  if grep -qF -- '找不到可执行的 verify-rig' "$TMP/miss.out"; then
    ok "缺 exe → 红，并说清缺什么"
  else
    no "缺 exe 红了，但没说清：$(tail -2 "$TMP/miss.out" | tr '\n' ' ')"
  fi
fi

echo
echo "---- $PASS pass / $FAIL fail ----"
[ "$FAIL" -eq 0 ]
