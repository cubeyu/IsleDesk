#!/usr/bin/env bash
# 取值开关的坏输入在命令行这一层的实测：只剩开关没跟值、坏段名、坏停车侧、坏数值参数。
#
# 为什么单测不够：`parse_segs` / `Park::parse` 的单测直接调这两个函数，解不开就返回 `Err`；
# 但「命令行解不开之后退几、说了什么、有没有悄悄按默认值跑」全在 `main.rs` 的 `script_cli`
# 与 `drill_cli` 里。最要命的一种错法是 `arg_value` 找不到值就返回 `None`，与「这个开关没给」
# 长得一模一样 —— `--segs` 写在末尾会被当成没给、悄悄跑满四段，报表上看不出少跑了三段。
#
# 用法：bash tools/qa/arg_guard_smoke.sh [-Exe <verify-rig 路径>]
# 缺 exe 时判红，先 `cargo build -p verify-rig`。
set -u

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
EXE="$ROOT/target/debug/verify-rig"
SRC="$ROOT/tools/qa/verify-rig/src/main.rs"

while [ $# -gt 0 ]; do
  case "$1" in
    -Exe|--exe)
      shift
      [ $# -gt 0 ] || { echo "FAIL -Exe 后面缺路径"; exit 1; }
      EXE="$1"
      ;;
    -h|--help)
      echo "用法：bash tools/qa/arg_guard_smoke.sh [-Exe <verify-rig 路径>]"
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
if [ ! -f "$SRC" ]; then
  echo "FAIL 找不到源码 $SRC：登记表那两条断言没法做"
  exit 1
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
printf 't=0 w=192 e=leave\n' >"$TMP/hover.log"

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); echo "ok    $*"; }
no() { FAIL=$((FAIL + 1)); echo "FAIL  $*"; }

# 一次跑：$1 = 样本名，其后原样交给 exe（含子命令）。stdout / stderr 各自落盘，退出码单独记。
run() {
  local name="$1"
  shift
  "$EXE" "$@" >"$TMP/$name.out" 2>"$TMP/$name.err"
  eval "RC_$name=$?"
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

# $1 = 样本名，$2 = err / out，$3 = 必须出现的一句话，$4 = 为什么
has() {
  local name="$1" chan="$2" needle="$3" why="$4"
  if grep -qF -- "$needle" "$TMP/$name.$chan"; then
    ok "$why"
  else
    no "$why（$chan 里没有「$needle」）"
  fi
}

hasnt() {
  local name="$1" chan="$2" needle="$3" why="$4"
  if grep -qF -- "$needle" "$TMP/$name.$chan"; then
    no "$why（$chan 里不该有「$needle」）"
  else
    ok "$why"
  fi
}

# 出错那一趟不许往管道里吐东西：这些样本全是输入就解不开，一份脚本都没生成，不应有正文。
stdout_empty() {
  local name="$1" why="$2"
  if [ -s "$TMP/$name.out" ]; then
    no "$why（stdout 有 $(wc -c <"$TMP/$name.out" | tr -d ' ') B：$(head -1 "$TMP/$name.out")）"
  else
    ok "$why"
  fi
}

# ---- A：`--segs` 写在末尾，后面没跟值 ----
run A script --rect 864,0,192,36 --segs
rc_is A 9 "A 只剩开关没跟值退 9"
has A err '`--segs` 后面没跟值' "A 点名是哪个开关"
has A err '当成「没给」会让这一趟按默认值跑' "A 说清了为什么不能当成没给"
stdout_empty A "A 不许吐脚本正文"
hasnt A err 'seg=expand' "A 不许悄悄跑满四段"

# ---- B：`--park` 同理 ----
run B script --rect 864,0,192,36 --park
rc_is B 9 "B 只剩开关没跟值退 9"
has B err '`--park` 后面没跟值' "B 点名是 `--park`"

# ---- C：`--screen` 同理，且不许悄悄退回自动取屏 ----
run C script --rect 864,0,192,36 --screen
rc_is C 9 "C 只剩开关没跟值退 9"
has C err '`--screen` 后面没跟值' "C 点名是 `--screen`"
hasnt C err '屏从哪来' "C 不许悄悄去自动取屏"
stdout_empty C "C 不许吐脚本正文"

# ---- D：`--rect` 同理（原先退 9 但只打整页用法，认不出是哪个开关）----
run D script --rect
rc_is D 9 "D 只剩开关没跟值退 9"
has D err '`--rect` 后面没跟值' "D 点名是 `--rect`"

# ---- E：drill 一侧也由同一处兜住，且不许先建证据目录 ----
run E drill --hover-log "$TMP/hover.log" --rect 864,0,192,36 --evidence-dir "$TMP/evE" --segs
rc_is E 9 "E drill 上也算缺值"
has E err '`--segs` 后面没跟值' "E 走的是缺值那条，不是整页用法"
if [ -e "$TMP/evE" ]; then
  no "E 缺值没到动盘那一步，证据目录不该建（现在存在）"
else
  ok "E 证据目录没建"
fi

# ---- F：不认识的段名 ----
run F script --rect 864,0,192,36 --segs hover
rc_is F 2 "F 坏段名退 2"
has F err '不认识' "F 说了段名不认识"
has F err '只认 expand / collapse / sweep / blip' "F 列了认哪些"
has F err '不分大小写' "F 说了大小写不影响"
stdout_empty F "F 不许吐脚本正文"

# ---- G：同一段写两遍 ----
run G script --rect 864,0,192,36 --segs expand,expand
rc_is G 2 "G 重复段名退 2"
has G err '写了两遍' "G 说了是重复"

# ---- H：只给逗号 ----
run H script --rect 864,0,192,36 --segs ,,
rc_is H 2 "H 空列表退 2"
has H err '段名列表是空的' "H 说了列表是空的"

# ---- I：逗号两侧的空格照旧容忍，且顺序保留 ----
run I script --rect 864,0,192,36 "--segs= expand , collapse "
rc_is I 0 "I 带空格的段名列表照旧能用"
has I out 'seg=expand' "I 第一段还是 expand"
has I out 'seg=collapse' "I 第二段还是 collapse"
hasnt I out 'seg=sweep' "I 没给的两段不许自己长出来"

# ---- J：大写照收，但正文与摘要里一律写小写 ----
run J script --rect 864,0,192,36 "--segs=EXPAND, sweep"
rc_is J 0 "J 大写段名也收"
has J out 'seg=expand' "J 正文里写的是规范小写"
hasnt J out 'seg=EXPAND' "J 正文里不许留大写"
has J out '段 expand,sweep' "J 正文表头写的是规范小写"

# ---- K：大小写不同也算同一段 ----
run K script --rect 864,0,192,36 --segs Expand,expand
rc_is K 2 "K 换个大写写法仍是重复"
has K err '写了两遍' "K 说了是重复"

# ---- L：停车侧拼错 ----
run L script --rect 864,0,192,36 --park leftt
rc_is L 2 "L 坏停车侧退 2（与坏段名同一档）"
has L err '停车侧只认 left / right' "L 说了只认哪两个"
has L err '实得 `leftt`' "L 回显了人敲的那一份"
hasnt L err '生成失败' "L 是输入解不开，不是生成失败"
stdout_empty L "L 不许吐脚本正文"

# ---- M：停车侧大写照收 ----
run M script --rect 864,0,192,36 --park LEFT
rc_is M 0 "M 大写停车侧也收"
has M err '停车侧 left' "M 摘要里写的是规范小写"

# ---- N：停车侧给空串 ----
run N script --rect 864,0,192,36 --park ""
rc_is N 2 "N 空串退 2"
has N err '停车侧只认 left / right' "N 说了只认哪两个"

# ---- O / P：数值参数不是数 / 负数 ----
run O script --rect 864,0,192,36 --base abc
rc_is O 9 "O --base 不是数退 9"
has O err '不是非负整数' "O 说了要非负整数"
run P script --rect 864,0,192,36 --base -1
rc_is P 9 "P --base 负数退 9"

# ---- Q / R / S / T：--tol 的区间与不是数 ----
run Q drill --hover-log "$TMP/hover.log" --rect 864,0,192,36 --evidence-dir "$TMP/evQ" --tol 0
rc_is Q 9 "Q --tol 0 退 9"
has Q err '出了区间' "Q 说了出区间"
run R drill --hover-log "$TMP/hover.log" --rect 864,0,192,36 --evidence-dir "$TMP/evR" --tol 1001
rc_is R 9 "R --tol 1001 退 9"
has R err '出了区间' "R 说了出区间"
run S drill --hover-log "$TMP/hover.log" --rect 864,0,192,36 --evidence-dir "$TMP/evS" --tol abc
rc_is S 9 "S --tol 不是数退 9"
has S err '不是非负整数' "S 说了要非负整数"
run T drill --hover-log "$TMP/hover.log" --rect 864,0,192,36 --evidence-dir "$TMP/evT" --tol 1000
rc_is T 2 "T 区间上界本身能收（退 2 是 Linux 不跑演练，不是参数错）"
hasnt T err '出了区间' "T 不许把区间上界判成出界"

# ---- U：登记表与 `arg_value` 的调用点不许各走各的 ----
# 只看 `arg_value(args, "--x")` 这一种写法（`arg_value(&args, ...)` 那几处是 check 子命令，
# 同样只有这一种取值方式；两种写法都要在登记表里）。
USED=$(grep -o 'arg_value([&]*args, "--[a-z-]*"' "$SRC" | sed 's/.*"\(--[a-z-]*\)"/\1/' | sort -u)
LISTED=$(sed -n '/^const VALUE_FLAGS/,/^];/p' "$SRC" | grep -o '"--[a-z-]*"' | tr -d '"' | sort -u)
MISSING=$(comm -23 <(echo "$USED") <(echo "$LISTED"))
STALE=$(comm -13 <(echo "$USED") <(echo "$LISTED"))
if [ -z "$MISSING" ]; then
  ok "U 每个取值开关都登记了（$(echo "$USED" | wc -l | tr -d ' ') 个）"
else
  no "U 有取值开关没登记，末尾写它就等于没给：$(echo "$MISSING" | tr '\n' ' ')"
fi
if [ -z "$STALE" ]; then
  ok "U 登记表里没有不再取值的开关"
else
  no "U 登记表里有没人取值的开关（会误伤布尔开关）：$(echo "$STALE" | tr '\n' ' ')"
fi

# ---- V：布尔开关与不吃参数的子命令不许被这道闸误伤 ----
run V1 script --rect 864,0,192,36 --i-approve-desktop-takeover
rc_is V1 0 "V1 末尾的布尔开关不触发缺值闸"
run V2 --list
rc_is V2 0 "V2 --list 照旧能用"
has V2 out 'A 启窗' "V2 清单打出来了"
run V3 screen
rc_is V3 2 "V3 不吃参数的 screen 照旧退 2"

echo
echo "---- $PASS pass / $FAIL fail ----"
[ "$FAIL" -eq 0 ]
