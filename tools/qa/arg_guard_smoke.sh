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
    -Src|--src)
      shift
      [ $# -gt 0 ] || { echo "FAIL -Src 后面缺路径"; exit 1; }
      SRC="$1"
      ;;
    -h|--help)
      echo "用法：bash tools/qa/arg_guard_smoke.sh [-Exe <verify-rig 路径>] [-Src <main.rs 路径>]"
      echo "     -Src 只给负控用：拿一份故意写歪的白名单去验「X 段」能不能判红。"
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

# ---- V：布尔开关与不吃参数的子命令不许被这两道闸误伤 ----
# 原先这一条断言 `script … --i-approve-desktop-takeover` 退 0（布尔开关不许触发缺值闸）。
# 第一百二十批起 `script` 不认这个开关（它本来就不碰桌面，给了也是空话），改钉新口径：
# 退 9、而且是「不认识的开关」，不是「后面没跟值」——两道闸各管各的，不许互相顶替。
run V1 script --rect 864,0,192,36 --i-approve-desktop-takeover
rc_is V1 9 "V1 script 不吃批准开关，退 9"
has V1 err '不认识的开关' "V1 说是认不出的开关"
hasnt V1 err '后面没跟值' "V1 缺值闸不许替它背锅"
run V1b check d --i-approve-desktop-takeover --readout "$TMP/readout.txt"
rc_is V1b 2 "V1b check d 认批准开关（退 2 是这一台不是 Windows，不是参数错）"
hasnt V1b err '不认识的开关' "V1b 把批准开关放在最前面也不误伤"
run V2 --list
rc_is V2 0 "V2 --list 照旧能用"
has V2 out 'A 启窗' "V2 清单打出来了"
run V3 screen
rc_is V3 2 "V3 不吃参数的 screen 照旧退 2"

# ---- W：拼错的开关名不许被当成「这个开关没给」----
# 缺值闸只管「开关在、值没了」；开关名本身拼错（`--seg`）在 `arg_value` 那里仍然是 `None`，
# 于是照样悄悄按默认值跑。这一批把每个子命令认哪些开关做成白名单，不认识的当场退 9。
run W1 script --rect 864,0,192,36 --seg expand
rc_is W1 9 "W1 拼错的开关退 9"
has W1 err '不认识的开关 `--seg`' "W1 点名是哪个开关"
has W1 err '最接近的是 `--segs`' "W1 指出最可能是想写哪个"
stdout_empty W1 "W1 不许照着跑出一份四段脚本"
hasnt W1 err '变成 expand' "W1 不许把人敲的那个词当段名"

run W2 script --rect 864,0,192,36 --timing "$TMP/x.txt"
rc_is W2 9 "W2 别的子命令的开关也退 9"
has W2 err '是 `check` 的开关' "W2 说清它属于谁"
hasnt W2 err '最接近' "W2 知道归属就不再猜"

run W3 screen --rect 1,2,3,4
rc_is W3 9 "W3 screen 不吃任何开关"
has W3 err '什么都不吃' "W3 说清它什么都不吃"

run W4 compose --beats a --hover-log b --windows c --out d --tol 5
rc_is W4 9 "W4 compose 不吃 --tol"
has W4 err '`--tol` 是 `cursor` / `drill` 的开关' "W4 列全了谁吃这个开关"

run W5 script --rect 864,0,192,36 --out --weird
rc_is W5 9 "W5 值以双横线开头也拦（不然它会被当成路径）"
has W5 err '在等一个值' "W5 说清是上一个开关在等值"
has W5 err '`--out=…`' "W5 给出等号写法这条退路"

# 等号写法是正经写法，不许被白名单判成不认识的开关
run W6 script --rect 864,0,192,36 --out="$TMP/eq.txt"
rc_is W6 0 "W6 等号写法照旧能用"
if [ -s "$TMP/eq.txt" ]; then
  ok "W6 等号写法真把脚本写出去了（$(wc -c <"$TMP/eq.txt" | tr -d ' ') B）"
else
  no "W6 等号写法退 0 却没写出文件"
fi

# ---- Y：同一个开关给两遍，只有第一份会被读 ----
# `arg_value` 读第一个匹配就返回，第二份往后的值全被丢掉，退出码还是 0。于是
# `--rect 864,… --rect 1000,…` 会按 864 生成，写命令的人却以为改成了 1000。
run Y1 script --rect 864,0,192,36 --rect 1000,0,192,36 --out "$TMP/y1.txt"
rc_is Y1 9 "Y1 同一个开关给两遍退 9"
has Y1 err '`--rect` 给了两遍（第 2 个、第 4 个参数）' "Y1 点名开关与两处位置"
has Y1 err '只有第一份会被读（864,0,192,36）' "Y1 说清被用的是哪份"
has Y1 err '第二份（1000,0,192,36）会被静默丢掉' "Y1 说清被丢的是哪份"
if [ -e "$TMP/y1.txt" ]; then
  no "Y1 退 9 却仍写出了一份脚本"
else
  ok "Y1 一份脚本都没生成"
fi
stdout_empty Y1 "Y1 不许往管道里吐正文"

run Y2 script --rect=864,0,192,36 --out "$TMP/y2.txt" --rect 1000,0,192,36
rc_is Y2 9 "Y2 等号与空格混写也算两遍"
has Y2 err '（第 2 个、第 5 个参数）' "Y2 位置按真下标数，不按开关序号"

run Y3 check d --readout "$TMP/r1" --readout "$TMP/r2"
rc_is Y3 9 "Y3 check 的取值开关也拦"
has Y3 err '`--readout` 给了两遍' "Y3 点名是 --readout"

run Y4 cursor --script "$TMP/no-such.txt" --rect 1,2,3,4 --tol 50 --tol 80
rc_is Y4 9 "Y4 数值参数给两遍也拦"
has Y4 err '`--tol` 给了两遍' "Y4 点名是 --tol"

run Y5 script --rect 864,0,192,36 --park left --out "$TMP/y5.txt"
rc_is Y5 0 "Y5 各给一遍照旧能用"
if [ -s "$TMP/y5.txt" ]; then
  ok "Y5 正常写出脚本（$(wc -c <"$TMP/y5.txt" | tr -d ' ') B）"
else
  no "Y5 退 0 却没写出文件"
fi

run Y6 drill --rect 864,0,192,36 --segs expand --screen 0,0,2560,1440 --hover-log "$TMP/hover.log" --evidence-dir "$TMP/ev6" --tol 50
# Linux 上平台闸排在批准闸前面，所以这里退 2；Windows 上同一条命令才退 3。
rc_is Y6 2 "Y6 满参数、Linux 先撞平台闸退 2"
hasnt Y6 err '给了两遍' "Y6 不许把互不相同的开关当成重复"

# ---- Z：多出来的位置参数，没人认领就得当场退 ----
# `arg_value` 只往开关后面找值，裸写在命令里的 `864,0,192,36` 一句不提就丢了：
# `script 864,… --rect 1000,…` 会按 1000 生成、退 0，写命令的人以为自己改的是 864。
run Z1 script 864,0,192,36 --rect 1000,0,192,36 --out "$TMP/z1.txt"
rc_is Z1 9 "Z1 多出来的位置参数退 9"
has Z1 err '不吃位置参数：第 2 个参数 `864,0,192,36` 没有归属' "Z1 点名第几个、并原样回显"
has Z1 err '大概漏写了开关名：`--rect 864,0,192,36`' "Z1 说清它大概漏写了开关名"
has Z1 err '它认：--base --out --park --rect --screen --segs' "Z1 列出它认的开关"
if [ -e "$TMP/z1.txt" ]; then
  no "Z1 退 9 却仍写出了一份脚本"
else
  ok "Z1 一份脚本都没生成"
fi
stdout_empty Z1 "Z1 不许往管道里吐正文"

run Z2 script --rect 1000,0,192,36 864,0,192,36 --out "$TMP/z2.txt"
rc_is Z2 9 "Z2 裸词写在后面也拦"
has Z2 err '第 4 个参数 `864,0,192,36`' "Z2 位置按真下标数，不按开关序号"

run Z3 script --rect=864,0,192,36 "$TMP/z3.txt"
rc_is Z3 9 "Z3 等号写法自带值，后面的裸词没人认领"
has Z3 err '第 3 个参数' "Z3 等号写法不占下一个词"

run Z4 compose --beats b --hover-log h --windows w "$TMP/out.txt"
rc_is Z4 9 "Z4 非矩形的裸词也拦"
has Z4 err '第 8 个参数' "Z4 点名是第几个"
hasnt Z4 err '大概漏写了开关名' "Z4 不像矩形就不乱猜"

run Z5 check q
rc_is Z5 9 "Z5 check 的项名照旧走自己那道"
hasnt Z5 err '不吃位置参数' "Z5 位置闸不替 check 背锅"

# ---- AA：值的位置上站着另一个开关，先把错的说清 ----
# `arg_value` 只认位置、不问下一个词是什么。`--rect --segs expand` 里 `--segs` 被当成
# `--rect` 的值、`--segs` 等于没给，而真正的裸词 `expand` 反倒成了被点名的那个。
run AA1 script --rect --segs expand
rc_is AA1 9 "AA1 值的位置上站着开关退 9"
has AA1 err '`--rect`（第 2 个参数）在等一个值' "AA1 点名是哪个开关、第几个参数"
has AA1 err '`--segs`（第 3 个参数）' "AA1 点名站错位置的那个开关"
has AA1 err '开关不能当值' "AA1 说清开关不能当值"
has AA1 err '`--segs` 这一趟等于没给' "AA1 说清它这趟等于没给"
has AA1 err '`--rect=<值>` 这种带等号的形式' "AA1 给等号退路"
hasnt AA1 err '不吃位置参数' "AA1 不许再拿裸词顶罪"
stdout_empty AA1 "AA1 不许往管道里吐正文"

run AA2 script --rect 864,0,192,36 --out --park left
rc_is AA2 9 "AA2 路径位被开关占了也拦"
has AA2 err '`--out`（第 4 个参数）' "AA2 点名 --out"
has AA2 err '`--park` 被当成了 `--out` 的值' "AA2 说清谁被当成了谁的值"

run AA3 script --rect 864,0,192,36 --base --park left
rc_is AA3 9 "AA3 数值位被开关占了也拦"
has AA3 err '`--base`（第 4 个参数）' "AA3 点名 --base"

run AA4 script --rect=--segs --out "$TMP/aa4.txt"
rc_is AA4 2 "AA4 等号写法过这道闸，交给值解析退 2"
has AA4 err '矩形要四个数' "AA4 骂的是值本身解不开"
hasnt AA4 err '开关不能当值' "AA4 等号写法不算「值被占」"

run AA5 script --rect 864,0,192,36 --out "$TMP/aa5.txt" --park left
rc_is AA5 0 "AA5 各给一遍照旧能用"
if [ -s "$TMP/aa5.txt" ]; then
  ok "AA5 正常写出脚本（$(wc -c <"$TMP/aa5.txt" | tr -d ' ') B）"
else
  no "AA5 退 0 却没写出文件"
fi

# 布尔开关不吞值：批准开关后面跟一个开关是正常的，不许被这道闸误伤。
run AA6 drill --i-approve-desktop-takeover --rect 864,0,192,36 --segs expand --screen 0,0,2560,1440 --hover-log "$TMP/hover.log" --evidence-dir "$TMP/aa6ev" --tol 50
rc_is AA6 2 "AA6 Linux 上 drill 先撞平台闸退 2"
hasnt AA6 err '开关不能当值' "AA6 批准开关后跟开关不算值被占"

# ---- AB：带了等号、等号后面空着，不算给了值 ----
# `arg_value` 对 `--rect=` 返回 `Some("")`，与「给了个空值」同形：`--rect=` 要走到解矩形
# 那一刻才炸成「实得 ""」，`--out=` 更晚，要落盘才炸成「写不了 ``」。错的是那个空串，
# 不是「没给值」，看不出该往哪儿改。闸排在缺值之后、未知开关之前。
run AB1 script --rect= --out "$TMP/ab1.txt"
rc_is AB1 9 "AB1 等号后面空着当场拦下"
has AB1 err '`--rect`（第 2 个参数）带了等号' "AB1 点名是哪个开关、第几个参数"
has AB1 err '等号后面一个字符都没有' "AB1 说清是等号后面空着"
has AB1 err '等号后面空着不算给了值' "AB1 说清这不等于给了值"
has AB1 err '直到解值或落盘那一刻才炸' "AB1 说清原先是走到哪一步才炸"
has AB1 err '把值补在等号后面（`--rect=<值>`）' "AB1 给补值那条路"
has AB1 err '把值放在下一个词（`--rect <值>`）' "AB1 给去掉等号那条路"
hasnt AB1 err '矩形要四个数' "AB1 不许再让空串去撞解矩形"
hasnt AB1 err '写不了' "AB1 不许等到落盘才报"
stdout_empty AB1 "AB1 不许往管道里吐正文"
if [ -e "$TMP/ab1.txt" ]; then
  no "AB1 退 9 却还写出了文件"
else
  ok "AB1 退 9 一个文件都没落"
fi

run AB2 script --out= --rect 864,0,192,36
rc_is AB2 9 "AB2 落盘那一处也提前拦"
has AB2 err '`--out`（第 2 个参数）带了等号' "AB2 点名 --out"
hasnt AB2 err '写不了' "AB2 不许等到落盘才炸"
has AB2 err '把值补在等号后面（`--out=<值>`）' "AB2 退路按 --out 给"

# 段名本来有自己的空表文案，闸更早 —— 这一条把「谁先说话」钉住，免得以后叠出两份口径。
run AB3 script --segs= --rect 864,0,192,36 --out "$TMP/ab3.txt"
rc_is AB3 9 "AB3 段名等号空着也归这道闸"
has AB3 err '`--segs`（第 2 个参数）带了等号' "AB3 点名 --segs"
hasnt AB3 err '段名列表是空的' "AB3 不再走到段名解析那一层"
if [ -e "$TMP/ab3.txt" ]; then
  no "AB3 退 9 却还写出了文件"
else
  ok "AB3 退 9 一个文件都没落"
fi

# 等号后面真有东西就一个字都不许多说
run AB4 script --rect=864,0,192,36 --out "$TMP/ab4.txt"
rc_is AB4 0 "AB4 等号后写了值照旧能用"
hasnt AB4 err '带了等号' "AB4 不许误报"
if [ -s "$TMP/ab4.txt" ]; then
  ok "AB4 正常写出脚本（$(wc -c <"$TMP/ab4.txt" | tr -d ' ') B）"
else
  no "AB4 退 0 却没写出文件"
fi

# 排位：未知开关与空值同时出现，先报「值压根没给」，再报「认不出的开关」
run AB5 script --shape --rect=
rc_is AB5 9 "AB5 两个毛病都在也退 9"
has AB5 err '`--rect`（第 3 个参数）带了等号' "AB5 先报空值那一条"
hasnt AB5 err '不认识的开关' "AB5 空值闸排在未知开关之前"

# 布尔开关没有值可缺：带等号不许被缺值闸冒名，但也不能一路走到平台闸 / 批准闸上——
# 那两个说法都是「缺批准」「这一台不是 Windows」，指不到「你写了等号」。
# 第一百三十二批起它自己有一道前置闸：退 9，点名是那截等号，并回显人敲的那一整词。
run AB6 drill --i-approve-desktop-takeover= --rect 864,0,192,36 --segs expand --screen 0,0,2560,1440 --hover-log "$TMP/ab6.log" --evidence-dir "$TMP/ab6ev" --tol 50
rc_is AB6 9 "AB6 批准开关带等号当场退 9"
has AB6 err '只认原样那一个词' "AB6 说清它没有值"
hasnt AB6 err '带了等号，等号后面一个字符都没有' "AB6 不许被缺值闸冒名"
hasnt AB6 err '拒绝执行' "AB6 不许落到批准闸那句「拒绝执行」上"
run AB6b drill --i-approve-desktop-takeover=1 --rect 864,0,192,36 --segs expand --screen 0,0,2560,1440 --hover-log "$TMP/ab6b.log" --evidence-dir "$TMP/ab6bev" --tol 50
rc_is AB6b 9 "AB6b 带值的写法也退 9"
has AB6b err '`--i-approve-desktop-takeover=1` 等于没批准' "AB6b 回显人敲的那一整词"
run AB6c drill --i-approve-desktop-takeover 1 --rect 864,0,192,36 --segs expand --screen 0,0,2560,1440 --hover-log "$TMP/ab6c.log" --evidence-dir "$TMP/ab6cev" --tol 50
rc_is AB6c 9 "AB6c 空格写法留下一个没人认领的词，退 9"
has AB6c err '也不吃值' "AB6c 说清批准开关不吃值"
hasnt AB6c err '大概漏写了开关名' "AB6c 别把人往「漏写 --rect」上带"

# 枚举类也走同一道：`--park=` 不再往后走到停车侧解析
run AB7 script --rect 864,0,192,36 --out "$TMP/ab7.txt" --park=
rc_is AB7 9 "AB7 --park= 也拦"
has AB7 err '`--park`（第 6 个参数）带了等号' "AB7 点名 --park 与位置"
hasnt AB7 err '停车侧只认 left / right' "AB7 不再走到停车侧解析"

# ---- AC：闭集开关的空值文案要把可取值还回去 ----
# 第一百二十四批的代价：`--segs=` 原先报「段名列表是空的：至少给一段（expand / collapse /
# sweep / blip）」，`--park=` 原先报「停车侧只认 left / right，实得 ``」—— 两道闸接走之后
# 可取值一个不剩，写命令的人得再翻 `usage()`。这一批把这句话接回缺值闸与等号空值闸。
run AC1 script --segs= --rect 864,0,192,36 --out "$TMP/ac1.txt"
rc_is AC1 9 "AC1 等号空着的段名照旧退 9"
has AC1 err '`--segs` 认的值' "AC1 补回「认哪些值」那一行"
has AC1 err 'expand / collapse / sweep / blip' "AC1 四个段名一个不少"
has AC1 err '逗号' "AC1 说清多段怎么写"
hasnt AC1 err '段名列表是空的' "AC1 不走到段名解析，改由闸给清单"
stdout_empty AC1 "AC1 不许往管道里吐正文"
if [ -e "$TMP/ac1.txt" ]; then
  no "AC1 退 9 却还写出了脚本"
else
  ok "AC1 退 9 一份脚本都没生成"
fi
ac1_lines=$(wc -l <"$TMP/AC1.err" | tr -d ' ')
if [ "$ac1_lines" = "4" ]; then
  ok "AC1 正好四行：病因 / 后果 / 可取值 / 退路"
else
  no "AC1 行数是 $ac1_lines，应为 4（病因 / 后果 / 可取值 / 退路）"
fi

run AC2 script --park= --rect 864,0,192,36 --out "$TMP/ac2.txt"
rc_is AC2 9 "AC2 等号空着的停车侧退 9"
has AC2 err 'left / right' "AC2 补回两个停车侧"
has AC2 err '停车侧只认这两个词' "AC2 这句只在此处出现，不顶替真正的解析文案"

# 缺值闸同一句话同一个来源：只剩开关没跟值时也把可取值给出来
run AC3 script --rect 864,0,192,36 --segs
rc_is AC3 9 "AC3 只剩 --segs 没跟值退 9"
has AC3 err '`--segs` 后面没跟值' "AC3 缺值那句话照旧"
has AC3 err 'expand / collapse / sweep / blip' "AC3 缺值时也给段名清单"
if [ "$(wc -l <"$TMP/AC3.err" | tr -d ' ')" = "2" ]; then
  ok "AC3 两行：缺值 + 可取值"
else
  no "AC3 行数不是 2（$(wc -l <"$TMP/AC3.err" | tr -d ' ')）"
fi

run AC4 script --rect 864,0,192,36 --park
rc_is AC4 9 "AC4 只剩 --park 没跟值退 9"
has AC4 err 'left / right' "AC4 缺值时也给停车侧的两个值"

# 不是闭集的开关一个字都不许多说：路径 / 矩形没有可枚举的取值，编一句就是误导
run AC5 script --rect= --out "$TMP/ac5.txt"
rc_is AC5 9 "AC5 非闭集开关照旧退 9"
hasnt AC5 err '认的值' "AC5 --rect 不许编「认哪些值」"
run AC6 script --rect 864,0,192,36 --screen= --out "$TMP/ac6.txt"
rc_is AC6 9 "AC6 --screen= 也归等号空值闸"
hasnt AC6 err '认的值' "AC6 --screen 也不许编「认哪些值」"

# ---- AD：采样周期越界在命令行就拦，且不许被文件错遮住 ----
# 第一百二十五批实测：`--period 3` 要走到 `collect::plan` 才报，退 2；而 `collect` 是先读
# 脚本文件，`--period 0` 配上不存在的脚本时只报「读不了 …」，周期越界一个字没提 —— 参数错
# 被文件错整个遮住。同一件事 `--tol` 在命令行解完就退 9，两处口径不一。
# 这一批把区间提到命令行，排在读文件、取屏、生成、建证据目录之前。
printf 'seg=expand\tbase=1000\tt=0\tx=624\ty=18\nseg=expand\tbase=1000\tt=800\tx=864\ty=18\n' >"$TMP/path126.txt"
run AD1 collect --script "$TMP/nope126.txt" --beats-out "$TMP/ad1b.txt" --windows-out "$TMP/ad1w.txt" --period 0
rc_is AD1 9 "AD1 --period 0 退 9"
has AD1 err '出了区间' "AD1 说了出区间"
has AD1 err '5…1000' "AD1 点名区间 5…1000"
hasnt AD1 err '读不了' "AD1 参数错不许被文件错遮住"
run AD2 collect --script "$TMP/path126.txt" --beats-out "$TMP/ad2b.txt" --windows-out "$TMP/ad2w.txt" --period 3
rc_is AD2 9 "AD2 --period 3 退 9"
hasnt AD2 err '编不出时间表' "AD2 不许等到编时间表才说"
run AD3 collect --script "$TMP/path126.txt" --beats-out "$TMP/ad3b.txt" --windows-out "$TMP/ad3w.txt" --period 1001
rc_is AD3 9 "AD3 --period 1001 退 9"
has AD3 err '5…1000' "AD3 上界外面也点名区间"
run AD4 drill --hover-log "$TMP/hover.log" --rect 864,0,192,36 --evidence-dir "$TMP/evAD4" --period 3
rc_is AD4 9 "AD4 drill --period 3 退 9"
if [ -e "$TMP/evAD4" ]; then
  no "AD4 参数错却先把证据目录建起来了"
else
  ok "AD4 参数错时证据目录一项没建"
fi
hasnt AD4 err '坐标框架' "AD4 不许先取屏、生成脚本再报参数错"
run AD5 collect --script "$TMP/path126.txt" --beats-out "$TMP/ad5b.txt" --windows-out "$TMP/ad5w.txt" --period 5
rc_is AD5 2 "AD5 下界 5 ms 本身能收（退 2 是 Linux 不驱动光标）"
hasnt AD5 err '出了区间' "AD5 不许把下界判成出界"
run AD6 collect --script "$TMP/path126.txt" --beats-out "$TMP/ad6b.txt" --windows-out "$TMP/ad6w.txt" --period 1000
rc_is AD6 2 "AD6 上界 1000 ms 本身能收（退 2 是 Linux 不驱动光标）"
hasnt AD6 err '出了区间' "AD6 不许把上界判成出界"

# ---- AE：--lead 越界在命令行就拦，顶到 u64 上沿不许 panic ----
# 第一百二十七批实测（改之前）：`drill --lead 18446744073709551615` 直接
# `attempt to add with overflow`，rc=101；`--lead 99999999999` 照跑，段标到十万亿毫秒之后；
# `--lead 0` 也不拦，第一段立刻到期。区间定成「一个采样周期 + 100 ms … 60000 ms」。
run AE1 drill --rect 864,0,192,36 --hover-log "$TMP/hover.log" --evidence-dir "$TMP/evAE1" --lead 18446744073709551615
rc_is AE1 9 "AE1 --lead u64::MAX 退 9 而不是 panic 101"
has AE1 err '出了区间' "AE1 说了出区间"
has AE1 err '125…60000' "AE1 点名区间 125…60000（周期 25 时）"
hasnt AE1 err 'panicked' "AE1 不许 panic"
if [ -e "$TMP/evAE1" ]; then
  no "AE1 参数错却先把证据目录建起来了"
else
  ok "AE1 参数错时证据目录一项没建"
fi
run AE2 drill --rect 864,0,192,36 --hover-log "$TMP/hover.log" --evidence-dir "$TMP/evAE2" --lead 0
rc_is AE2 9 "AE2 --lead 0 退 9"
has AE2 err '迟到超过两拍' "AE2 说清下限的症状不是「值不认识」"
has AE2 err '一个采样周期（25 ms）' "AE2 下限要带上当前周期"
run AE3 drill --rect 864,0,192,36 --hover-log "$TMP/hover.log" --evidence-dir "$TMP/evAE3" --lead 60001
rc_is AE3 9 "AE3 --lead 60001 退 9"
has AE3 err '真要卡某个时刻' "AE3 上限要说清「这不是另一件事」"
run AE4 drill --rect 864,0,192,36 --hover-log "$TMP/hover.log" --evidence-dir "$TMP/evAE4" --lead 125
rc_is AE4 2 "AE4 下界 125 ms 本身能收（退 2 是 Linux 不驱动光标）"
hasnt AE4 err '出了区间' "AE4 不许把下界判成出界"
run AE5 drill --rect 864,0,192,36 --hover-log "$TMP/hover.log" --evidence-dir "$TMP/evAE5" --lead 60000
rc_is AE5 2 "AE5 上界 60000 ms 本身能收"
hasnt AE5 err '出了区间' "AE5 不许把上界判成出界"
run AE6 drill --rect 864,0,192,36 --hover-log "$TMP/hover.log" --evidence-dir "$TMP/evAE6" --lead 124
rc_is AE6 9 "AE6 差 1 ms 也要拦"
has AE6 err '出了区间' "AE6 下界外面点名出区间"
# 同一族：`--base` 也能把时间线顶到上沿。改之前 `script --base 18446744073709551600`
# 在段长 + 沉降那一句上 panic（rc 101），现在退 2 并说清「加不动」。
run AE7 script --rect 864,0,192,36 --segs expand --base 18446744073709551600
rc_is AE7 2 "AE7 --base 顶沿退 2"
has AE7 err '超出 64 位刻度' "AE7 说清是刻度加不动"
hasnt AE7 err 'panicked' "AE7 不许 panic"
printf 'seg=expand\tbase=18446744073709551615\tt=0\tx=960\ty=10\nseg=expand\tt=520\tx=960\ty=18\n' >"$TMP/huge127.txt"
run AE8 cursor --script "$TMP/huge127.txt" --rect 864,0,192,36
rc_is AE8 0 "AE8 手写脚本把 base 写到顶沿也能算几何"
has AE8 out '几何见证' "AE8 照样给出几何见证"

# ---- AF：一张计划的规模有上限 ----
# 第一百二十八批实测（改之前）：一段 `t=0…10000000` 配 `--period 5` 排出 400 万步、用时
# 2425 ms；段长写到 20000000 → 800 万步、4776 ms（近似线性）。脚本里 `t=` 写多长就排多少，
# 没有任何上限 —— 10 亿毫秒就是 4 亿步，先吃光内存再谈「采不上」。上限定成 2,000,000 步
# （5 ms 周期折合约 5000 s 墙钟），超了当场退 2 并点名是哪一段、它一个人要多少拍。
printf 'seg=expand\tbase=1000\tt=0\tx=624\ty=18\nseg=expand\tt=10000000\tx=864\ty=18\n' >"$TMP/long128.txt"
printf 'seg=expand\tbase=1000\tt=0\tx=624\ty=18\nseg=expand\tt=25000000\tx=864\ty=18\n' >"$TMP/long128c.txt"
printf 'seg=expand\tbase=1000\tt=0\tx=624\ty=18\nseg=expand\tt=100000\tx=864\ty=18\n' >"$TMP/mid128.txt"
t0=$(date +%s%N)
run AF1 collect --script "$TMP/long128.txt" --beats-out "$TMP/af1b.txt" --windows-out "$TMP/af1w.txt" --period 5
rc_is AF1 2 "AF1 段长 1000 万毫秒配 5 ms 周期被拒（退 2）"
has AF1 err '超过上限' "AF1 说了超上限"
has AF1 err '2000000' "AF1 把上限数写出来"
has AF1 err '段 `expand`' "AF1 点名是哪一段"
has AF1 err '2000001 拍' "AF1 说清这一段一个人要多少拍"
has AF1 err '47 B 一步折合约 179 MB' "AF1 把步数折成内存量级（只说步数等于没量感）"
has AF1 err '上限 2000000 步（同样折合约 90 MB）' "AF1 上限也折成 MB，与实测 92,160 kB 对得上"
has AF1 err '`--period` 放疏或缩短段长' "AF1 给退路"
hasnt AF1 err 'panicked' "AF1 不许 panic"
af1_ms=$(( ($(date +%s%N) - t0) / 1000000 ))
if [ "$af1_ms" -lt 1500 ]; then
  ok "AF1 拒在铺网格之前（$af1_ms ms；改之前排完 400 万步要 2425 ms）"
else
  no "AF1 拒得太晚（$af1_ms ms）：像是先铺了 400 万步再拒"
fi
run AF2 collect --script "$TMP/long128c.txt" --beats-out "$TMP/af2b.txt" --windows-out "$TMP/af2w.txt" --period 5
rc_is AF2 2 "AF2 更长的段同样被拒"
has AF2 err '5000001 拍' "AF2 拍数按段长 ÷ 周期现算"
has AF2 err '10000004 步' "AF2 把整张计划的步数写出来"
has AF2 err '约 448 MB' "AF2 更长的段折算的内存也跟着长"
run AF3 collect --script "$TMP/long128.txt" --beats-out "$TMP/af3b.txt" --windows-out "$TMP/af3w.txt" --period 25
rc_is AF3 2 "AF3 同一份脚本换到 25 ms 周期就在限内（退 2 是 Linux 不驱动光标）"
hasnt AF3 err '超过上限' "AF3 不许把限内的踩成超限"
has AF3 err '800001 步' "AF3 照常解出时间表"
run AF4 collect --script "$TMP/mid128.txt" --beats-out "$TMP/af4b.txt" --windows-out "$TMP/af4w.txt" --period 5
rc_is AF4 2 "AF4 10 万毫秒配 5 ms 周期也在限内"
hasnt AF4 err '超过上限' "AF4 小脚本不许被上限误伤"
has AF4 err '40001 步' "AF4 照常解出时间表"

# 累计超限：第一段自己没超（4,749,985 ms ÷ 5 ms = 949,998 拍、1,899,998 步），第二段把合计
# 推过线（2,100,002 步）。第一百二十九批把算账拆成单独一趟：前面几段再大也一步都不先排。
# 再钉两行用法里的数字：上限是量出来的（1.14 s / 90 MB），现场生成只有 359 / 1,756 步。
printf 'seg=expand\tbase=1000\tt=0\tx=624\ty=18\nseg=expand\tt=4749985\tx=864\ty=18\n' >"$TMP/cum129a.txt"
printf 'seg=sweep\tbase=4751000\tt=0\tx=624\ty=18\nseg=sweep\tt=500000\tx=864\ty=18\n' >"$TMP/cum129b.txt"
cat "$TMP/cum129a.txt" "$TMP/cum129b.txt" >"$TMP/cum129.txt"
t0=$(date +%s%N)
run AF5 collect --script "$TMP/cum129.txt" --beats-out "$TMP/af5b.txt" --windows-out "$TMP/af5w.txt" --period 5
af5_ms=$(( ($(date +%s%N) - t0) / 1000000 ))
rc_is AF5 2 "AF5 两段各自在限内、合计超了也拒（退 2）"
has AF5 err '段 `sweep`' "AF5 点名把它推过去的那一段"
has AF5 err '2100002 步' "AF5 报的是累计步数，不是单段"
hasnt AF5 err 'panicked' "AF5 不许 panic"
if [ "$af5_ms" -lt 800 ]; then
  ok "AF5 拒之前一步都没排（$af5_ms ms；排满第一段要 570 ms 上下）"
else
  no "AF5 拒得太晚（$af5_ms ms）：像是先把第一段的 190 万步排进内存再拒"
fi
run AF6 collect
rc_is AF6 9 "AF6 collect 不带参数退 9 并打用法"
has AF6 err '排满 2,000,000 步要 1.14 s、峰值 90 MB' "AF6 用法里写明上限是量出来的"
run AF7 drill
rc_is AF7 9 "AF7 drill 不带参数退 9 并打用法"
has AF7 err '25 ms 周期 359 步、5 ms 周期 1,756 步' "AF7 用法里写明现场生成到底排多少步"

# ---- X：白名单必须等于「这个子命令真吃的开关」，两个方向都比 ----
# 只比 Rust 单测能覆盖的那一半不够：白名单里多写一个开关，等于给那个开关重新开了
# 「静默忽略」的后门，而单测看不出某个子命令到底读不读它。这里按函数体逐个子命令核。
block_of() { sed -n '/^const SUB_FLAGS/,/^];/p' "$SRC"; }
# 条目会被 rustfmt 折成多行（`(` 一行、名字一行），awk 抓不住，交给 python 按
# `("名字", &[...])` 整块匹配；`("screen", &[])` 那种空表就返回空。
listed_for() {
  block_of | python3 -c '
import re, sys
sub = sys.argv[1]
txt = sys.stdin.read()
for m in re.finditer(r"\(\s*\"([a-z]+)\"\s*,\s*&\[(.*?)\],?\s*\)", txt, re.S):
    if m.group(1) == sub:
        for f in re.findall(r"\"(--[a-z-]+)\"", m.group(2)):
            print(f)
        if "APPROVE" in m.group(2):
            print("--i-approve-desktop-takeover")
' "$1"
}
body_of() { # 子命令 → 它的 *_cli 函数体；check 的开关在 main() 里解
  local fn="fn $1_cli("
  [ "$1" = "check" ] && fn="fn main("
  awk -v f="$fn" 'index($0, f) {on=1} on && /^fn / && !index($0, f) {exit} on {print}' "$SRC"
}
used_for() {
  body_of "$1" | grep -o 'arg_value([&]*args, "--[a-z-]*"' | sed 's/.*"\(--[a-z-]*\)"/\1/' >"$TMP/used_$1"
  if body_of "$1" | grep -q 'APPROVE'; then
    echo "--i-approve-desktop-takeover" >>"$TMP/used_$1"
  fi
  sort -u "$TMP/used_$1"
}
for sub in check collect compose cursor drill screen script; do
  listed_for "$sub" | sort -u >"$TMP/list_$sub"
  used_for "$sub" >"$TMP/use_$sub"
  hole=$(comm -23 "$TMP/list_$sub" "$TMP/use_$sub" | tr '\n' ' ')
  gap=$(comm -13 "$TMP/list_$sub" "$TMP/use_$sub" | tr '\n' ' ')
  n=$(wc -l <"$TMP/list_$sub" | tr -d ' ')
  if [ -n "${hole// /}" ]; then
    no "X \`$sub\` 的白名单里多写了没人读的开关（等于留了静默忽略的后门）：$hole"
  elif [ -n "${gap// /}" ]; then
    no "X \`$sub\` 真吃的开关没登记白名单（写它会被当成拼错）：$gap"
  else
    ok "X \`$sub\` 的白名单与它真吃的开关一致（$n 个）"
  fi
done

echo
echo "---- $PASS pass / $FAIL fail ----"
[ "$FAIL" -eq 0 ]
