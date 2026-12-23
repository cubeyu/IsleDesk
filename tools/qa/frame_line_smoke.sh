#!/usr/bin/env bash
# 「坐标框架」那一行在命令行这一层的实测。
#
# 为什么单测不够：`drill.rs` 的单测直接调 `frame_line(FrameSrc::…)`，四句话各自都钉住了；
# 但「这一趟到底选了哪一个 FrameSrc」是 `main.rs` 里的三路 match 决定的 —— 手写脚本走
# Handwritten、给了 `--screen` 走 Given、没给且自动取不到走 Missing。断开任何一处，
# 单测照旧全绿，报表却会说谎（比如自动取不到却写「按屏校验过」）。
#
# 这一支在 Linux 上跑：`drill` 不产报表，但坐标框架是 CLI 在动桌面之前定下的事实，
# 所以它照原话打在 stderr 上，跟「这一台不是 Windows」并排。
#
# 用法：bash tools/qa/frame_line_smoke.sh [-Exe <verify-rig 路径>]
# 缺 exe 时判红，先 `cargo build -p verify-rig`。
set -u

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
EXE="$ROOT/target/debug/verify-rig"

while [ $# -gt 0 ]; do
  case "$1" in
    -Exe|--exe)
      shift
      [ $# -gt 0 ] || { echo "FAIL -Exe 后面缺路径"; exit 1; }
      EXE="$1"
      ;;
    -h|--help)
      echo "用法：bash tools/qa/frame_line_smoke.sh [-Exe <verify-rig 路径>]"
      exit 0
      ;;
    *)
      echo "FAIL 不认识的参数：$1"
      exit 1
      ;;
  esac
  shift
done

if [ ! -x "$EXE" ]; then
  echo "FAIL 找不到可执行的 verify-rig：$EXE"
  echo "     先 cargo build -p verify-rig，或用 -Exe 指路径"
  exit 1
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); echo "ok    $*"; }
no() { FAIL=$((FAIL + 1)); echo "FAIL  $*"; }

# 一次跑：$1 = 样本名，其余是 drill 参数。stdout/stderr 各自落盘，退出码单独记。
run() {
  local name="$1"
  shift
  "$EXE" drill --hover-log "$TMP/none.log" "$@" >"$TMP/$name.out" 2>"$TMP/$name.err"
  eval "RC_$name=$?"
}

has() {
  local name="$1" needle="$2" why="$3"
  if grep -qF -- "$needle" "$TMP/$name.err"; then
    ok "$why"
  else
    no "$why（stderr 里没有「$needle」）"
  fi
}

hasnt() {
  local name="$1" needle="$2" why="$3"
  if grep -qF -- "$needle" "$TMP/$name.err"; then
    no "$why（stderr 里不该有「$needle」）"
  else
    ok "$why"
  fi
}

rc_is() {
  local name="$1" want="$2" why="$3"
  local got
  eval "got=\$RC_$name"
  if [ "$got" = "$want" ]; then
    ok "$why（rc=$got）"
  else
    no "$why（rc=$got，应为 $want）"
  fi
}

# 「坐标框架」这一行出现了几次：报表只许有一句，两句并存就说明有人把两条路的判断都打了。
frame_count() {
  local name="$1"
  grep -cF -- '坐标框架：' "$TMP/$name.err" || true
}

count_is() {
  local name="$1" want="$2" why="$3"
  local got
  got=$(frame_count "$name")
  if [ "$got" = "$want" ]; then
    ok "$why（$got 行）"
  else
    no "$why（$got 行，应为 $want）"
  fi
}

# ---- 夹具：一份真能被 `--script` 吃回去的脚本 ----
"$EXE" script --rect 864,0,192,36 --segs expand --screen 0,0,2560,1440 \
  --out "$TMP/script.txt" >"$TMP/fix.out" 2>"$TMP/fix.err"
FIX_RC=$?
if [ "$FIX_RC" != 0 ]; then
  no "夹具脚本生成失败（rc=$FIX_RC）：$(cat "$TMP/fix.err")"
  echo
  echo "---- $PASS pass / $FAIL fail ----"
  exit 1
fi

# ---- A：显式给屏 → Given ----
run A --rect 864,0,192,36 --segs expand --screen 0,0,2560,1440 --evidence-dir "$TMP/evA"
rc_is A 2 "A 非 Windows 上仍退 2"
count_is A 1 "A 只有一句坐标框架"
has A '坐标框架：现场生成，已给屏幕 0,0,2560,1440' "A 点名这块屏是人给的"
has A '按屏校验过' "A 说了停车点按屏校验过"
has A '不夹取坐标' "A 说了出屏报错而不是夹取"
hasnt A '自动取屏' "A 不许写成自动取的"
hasnt A '人手写脚本' "A 不许写成人手写脚本"

# ---- B：没给屏，自动也取不到（Linux 必然）→ Missing ----
run B --rect 864,0,192,36 --segs expand --evidence-dir "$TMP/evB"
rc_is B 2 "B 非 Windows 上仍退 2"
count_is B 1 "B 只有一句坐标框架"
has B '坐标框架：现场生成，没给 `--screen`，自动取屏也取不到' "B 说清了是自动取不到"
has B '只按非负校验' "B 说了退回到只按非负校验"
has B '给 `--screen` 才能拦住' "B 给了补校验的退路"
hasnt B '按屏校验过' "B 不许写成按屏校验过"
hasnt B '已给屏幕' "B 不许写成显式给屏"

# ---- C：人手写脚本 → Handwritten ----
run C --script "$TMP/script.txt" --evidence-dir "$TMP/evC"
rc_is C 2 "C 非 Windows 上仍退 2"
count_is C 1 "C 只有一句坐标框架"
has C '坐标框架：人手写脚本：视作自带坐标，未做屏内校验' "C 说清是人手写的、没校验"
hasnt C '按屏校验过' "C 不许写成按屏校验过"

# ---- D：越界直接失败 → 一句坐标框架都不许有 ----
run D --rect 2368,0,192,36 --segs expand --screen 0,0,2400,1440 --evidence-dir "$TMP/evD"
rc_is D 2 "D 越界退 2"
has D '现场生成脚本失败：' "D 用的是 drill 那句前缀"
count_is D 0 "D 失败了就不许报坐标框架"
if [ -e "$TMP/evD" ]; then
  no "D 越界时证据目录必须空（现在存在：$(ls -A "$TMP/evD" 2>/dev/null | tr '\n' ' '))"
else
  ok "D 越界时证据目录没建"
fi

# ---- E：三句话两两不同（同一块屏，人给的与人手写的必须读得出来）----
line_a=$(grep -F -- '坐标框架：' "$TMP/A.err" | head -1)
line_b=$(grep -F -- '坐标框架：' "$TMP/B.err" | head -1)
line_c=$(grep -F -- '坐标框架：' "$TMP/C.err" | head -1)
if [ -n "$line_a" ] && [ -n "$line_b" ] && [ -n "$line_c" ] \
   && [ "$line_a" != "$line_b" ] && [ "$line_a" != "$line_c" ] && [ "$line_b" != "$line_c" ]; then
  ok "E 三句话互不相同"
else
  no "E 三句话有重样的：A=「$line_a」 B=「$line_b」 C=「$line_c」"
fi

# ---- F：坐标框架行在「这一台不是 Windows」之前 ----
pos_frame=$(grep -boF -- '坐标框架：' "$TMP/A.err" | head -1 | cut -d: -f1)
pos_nowin=$(grep -boF -- '这一台不是 Windows' "$TMP/A.err" | head -1 | cut -d: -f1)
if [ -n "$pos_frame" ] && [ -n "$pos_nowin" ] && [ "$pos_frame" -lt "$pos_nowin" ]; then
  ok "F 坐标框架行排在「这一台不是 Windows」之前（$pos_frame < $pos_nowin）"
else
  no "F 顺序不对：坐标框架在 $pos_frame，不是 Windows 在 $pos_nowin"
fi

echo
echo "---- $PASS pass / $FAIL fail ----"
[ "$FAIL" -eq 0 ]
