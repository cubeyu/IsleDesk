#!/usr/bin/env bash
# `arg_guard_smoke.sh` 自己的负控：一个只会说谎的假 exe，逼它把每种谎都判红。
#
# 为什么要有：冒烟挂在 CI 上，没人看它跑出几个 ok。若它自己的断言写歪了（比如把「不许有」
# 写成「必须有」），真缺陷进来时它照样一路绿。这里逐个造坏法，每种都必须红在指定那一条上。
#
# 用法：bash tools/qa/arg_guard_smoke_negctl.sh
set -u

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
SMOKE="$ROOT/tools/qa/arg_guard_smoke.sh"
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

# 假 exe：绿分支必须跟真程序一致（正文、摘要、证据目录、退出码都照做），
# 否则一条坏法会带出一串与它无关的红，分不清是冒烟坏了还是假 exe 坏了。
cat >"$TMP/fake" <<'FAKE_EOF'
#!/usr/bin/env bash
set -u
mode="${FAKE_ARG_MODE:-good}"
sub="${1:-}"

has_flag() {
  local key="$1"
  shift
  local a
  for a in "$@"; do
    [ "$a" = "$key" ] && return 0
    case "$a" in "$key"=*) return 0 ;; esac
  done
  return 1
}

val() {
  local key="$1"
  shift
  while [ $# -gt 0 ]; do
    if [ "$1" = "$key" ]; then
      shift
      echo "${1:-}"
      return
    fi
    case "$1" in
      "$key"=*) echo "${1#*=}"; return ;;
    esac
    shift
  done
}

if [ "$sub" = "--list" ]; then
  echo "A 启窗   ：四表面窗口都在"
  exit 0
fi
if [ "$sub" = "screen" ]; then
  echo "没取到屏矩形" >&2
  exit 2
fi

# ---- 缺值闸 ----
LIST="--rect --segs --base --park --screen --out --tol --evidence-dir --hover-log"
[ "$mode" = "danglist" ] && LIST="--rect --segs --base --park --out --tol --evidence-dir --hover-log"
last=""
for a in "$@"; do last="$a"; done
is_value_flag() {
  case " $LIST " in *" $1 "*) return 0 ;; esac
  return 1
}
if [ -n "$last" ] && is_value_flag "$last" && [ "$mode" != "dangignored" ]; then
  if [ "$mode" = "evdirty" ]; then
    ev=$(val --evidence-dir "$@")
    [ -n "$ev" ] && mkdir -p "$ev"
  fi
  echo "\`$last\` 后面没跟值：要么给一个值（\`$last <值>\`，或 \`$last=<值>\`），要么整个去掉。当成「没给」会让这一趟按默认值跑，事后只能从结果倒着猜" >&2
  [ "$mode" = "dangrc0" ] && exit 0
  exit 9
fi

# ---- 停车侧 ----
park=""
if has_flag --park "$@"; then
  park=$(val --park "$@")
  low=$(printf '%s' "$park" | tr 'A-Z' 'a-z')
  case "$low" in
    left|right) park="$low" ;;
    *)
      if [ "$mode" = "parknoecho" ]; then
        echo "--park 有问题：停车侧只认 left / right" >&2
      else
        echo "--park 有问题：停车侧只认 left / right，实得 \`$park\`" >&2
      fi
      [ "$mode" = "park9" ] && exit 9
      exit 2
      ;;
  esac
fi
[ -z "$park" ] && park="left"

# ---- 数值参数 ----
if has_flag --base "$@"; then
  b=$(val --base "$@")
  case "$b" in
    ''|*[!0-9]*) [ "$mode" = "baseok" ] || { echo "--base \`$b\` 不是非负整数：invalid digit found in string" >&2; exit 9; } ;;
  esac
fi
if has_flag --tol "$@"; then
  t=$(val --tol "$@")
  case "$t" in
    ''|*[!0-9]*) echo "--tol \`$t\` 不是非负整数：invalid digit found in string" >&2; exit 9 ;;
  esac
  if [ "$t" -lt 1 ] || { [ "$t" -gt 1000 ] && [ "$mode" != "tolhigh" ]; }; then
    echo "--tol \`$t\` 出了区间 1…1000：容差 0 等于要求两拍落在同一毫秒" >&2
    exit 9
  fi
fi

# ---- 段名 ----
tokens() {
  printf '%s' "$1" | tr ',' '\n' | sed 's/^[[:space:]]*//; s/[[:space:]]*$//' | grep -v '^$' || true
}
segs="expand collapse sweep blip"
if has_flag --segs "$@"; then
  raw=$(val --segs "$@")
  if [ "$mode" = "segscase" ]; then
    toks=$(tokens "$raw")
  else
    toks=$(tokens "$raw" | tr 'A-Z' 'a-z')
  fi
  if [ -z "$toks" ]; then
    echo "--segs 有问题：段名列表是空的：至少给一段（expand / collapse / sweep / blip）" >&2
    exit 2
  fi
  unk=$(printf '%s\n' "$toks" | grep -vcE '^(expand|collapse|sweep|blip)$' || true)
  if [ "$unk" != "0" ]; then
    # stdoutnoise：解不开还往管道里吐了半份脚本 —— 用管道接的人会把它当成一次成功
    [ "$mode" = "stdoutnoise" ] && printf 'seg=expand\tbase=1000\tt=0\tx=624\ty=18\n'
    first=$(printf '%s\n' "$toks" | grep -vE '^(expand|collapse|sweep|blip)$' | head -1)
    echo "--segs 有问题：段名 \`$first\` 不认识（只认 expand / collapse / sweep / blip，不分大小写）" >&2
    exit 2
  fi
  if [ "$mode" = "segsdupcase" ]; then
    dup=$(tokens "$raw" | sort | uniq -d | head -1)
  else
    dup=$(printf '%s\n' "$toks" | sort | uniq -d | head -1)
  fi
  if [ -n "$dup" ]; then
    echo "--segs 有问题：段名 \`$dup\` 写了两遍：同一段在一份脚本里只能出现一次" >&2
    exit 2
  fi
  segs=$(printf '%s\n' "$toks" | tr '\n' ' ' | sed 's/ *$//')
fi

if [ "$sub" = "drill" ]; then
  ev=$(val --evidence-dir "$@")
  if [ -n "$ev" ]; then
    mkdir -p "$ev" && printf 'T0=864 +0 move\n' >"$ev/script.txt"
  fi
  echo "这一台不是 Windows：没有 SetCursorPos，演练跑不了。" >&2
  exit 2
fi

# ---- script 成功 ----
seg_list=$(printf '%s' "$segs" | tr ' ' ',')
if [ "$mode" = "segsloud" ]; then
  # 正文里留着人敲的那份大小写：`--segs EXPAND` 会写出 `seg=EXPAND`，下游按小写匹配就配不上
  body=$(tokens "$raw" | tr '\n' ' ' | sed 's/ *$//')
else
  body="$segs"
fi
printf '# verify-rig script 生成：岛矩形 864,0,192,36；停车侧 %s；段 %s\n' "$park" "$seg_list"
for s in $body; do
  printf 'seg=%s\tbase=1000\tt=0\tx=624\ty=18\n' "$s"
done
printf '%s 段 / 1000…9880 绝对毫秒 / 停车侧 %s\n' "$(printf '%s' "$segs" | wc -w | tr -d ' ')" "$park" >&2
exit 0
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
  if FAKE_ARG_MODE="$mode" run_smoke; then
    ok "假 exe「$mode」→ 绿"
  else
    no "假 exe「$mode」本该绿，却判红了：$(grep -F 'FAIL' "$TMP/last.out" | head -3 | tr '\n' ' ')"
  fi
}

# $2 是必须出现在输出里的红行片段：只判「红了」不够，得红在预期那条上。
expect_red() {
  local mode="$1" needle="$2"
  if FAKE_ARG_MODE="$mode" run_smoke; then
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
expect_red dangignored 'A 只剩开关没跟值退 9'
expect_red dangrc0 'A 只剩开关没跟值退 9'
expect_red danglist 'C 只剩开关没跟值退 9'
expect_red evdirty '证据目录不该建'
expect_red park9 'L 坏停车侧退 2'
expect_red parknoecho 'L 回显了人敲的那一份'
expect_red segscase 'J 大写段名也收'
expect_red segsdupcase 'K 换个大写写法仍是重复'
expect_red segsloud 'J 正文里不许留大写'
expect_red tolhigh 'R --tol 1001 退 9'
expect_red baseok 'O --base 不是数退 9'
expect_red stdoutnoise 'F 不许吐脚本正文'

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
