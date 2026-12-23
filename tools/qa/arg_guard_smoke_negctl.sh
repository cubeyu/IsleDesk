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
argv=("$@")

# 每个子命令认哪些开关：与 main.rs 的 SUB_FLAGS 一致。变异只走 -Src 那条路，这里不改。
known_flags() {
  case "$1" in
    check) echo "--evidence-dir --media-log --media-system --mem-external --readout --readout-system --timing --transport-log --i-approve-desktop-takeover" ;;
    collect) echo "--beats-out --period --script --windows-out --i-approve-desktop-takeover" ;;
    compose) echo "--beats --hover-log --out --windows" ;;
    cursor) echo "--product-hover --rect --script --tol" ;;
    drill) echo "--base --beats-out --evidence-dir --hover-log --lead --park --period --rect --screen --script --script-out --segs --timing-out --tol --windows-out --i-approve-desktop-takeover" ;;
    screen) echo "" ;;
    script) echo "--base --out --park --rect --screen --segs" ;;
    *) echo "" ;;
  esac
}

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

# ---- 批准开关带等号 ----
# 真程序在分派之前就拦：这个开关没有值，判定是「那一整个词恰好等于它」。
# 坏法 appeqignored 就让它一路滑到平台闸，报出来的是「这一台不是 Windows」——
# 正是第一百三十二批之前的样子，AB6 必须红在「当场退 9」那条上。
if [ "$mode" != "appeqignored" ]; then
  for a in "${argv[@]:1}"; do
    case "$a" in
      --i-approve-desktop-takeover=*)
        echo "\`--i-approve-desktop-takeover\` 后面跟了等号：这个开关没有值，只认原样那一个词。" >&2
        echo "写成 \`$a\` 等于没批准：各子命令的闸只会回一句「缺 \`--i-approve-desktop-takeover\`」。" >&2
        exit 9
        ;;
    esac
  done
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
# 闭集开关的「认哪些值」那一行。真程序把这张表放在 ENUM_VALUES，两道闸共用；
# 假 exe 这里必须照抄同一句，否则 good 分支先红在它身上（122/123/124 三批同一个坑）。
enum_line() {
  case "$1" in
    --park) echo "\`--park\` 认的值（停车侧只认这两个词）：left / right。" ;;
    --segs) echo "\`--segs\` 认的值（段名，多个用逗号隔开）：expand / collapse / sweep / blip。" ;;
  esac
}
if [ -n "$last" ] && is_value_flag "$last" && [ "$mode" != "dangignored" ]; then
  if [ "$mode" = "evdirty" ]; then
    ev=$(val --evidence-dir "$@")
    [ -n "$ev" ] && mkdir -p "$ev"
  fi
  echo "\`$last\` 后面没跟值：要么给一个值（\`$last <值>\`，或 \`$last=<值>\`），要么整个去掉。当成「没给」会让这一趟按默认值跑，事后只能从结果倒着猜" >&2
  [ "$mode" != "enumnone" ] && enum_line "$last" >&2
  [ "$mode" = "dangrc0" ] && exit 0
  exit 9
fi

# ---- 等号后面空着闸 ----
# 真程序里这道排在缺值之后、未知开关之前：两者都是「值压根没给」，先把确定的那条说清。
# VALUE_LIST 与 takes_value_flag 提前到这里，后面「值的位置」那道闸接着用同一份名单。
VALUE_LIST="--base --beats --beats-out --evidence-dir --hover-log --lead --media-log --media-system --mem-external --out --park --period --product-hover --readout --readout-system --rect --screen --script --script-out --segs --timing --timing-out --tol --transport-log --windows --windows-out"
takes_value_flag() {
  case " $VALUE_LIST " in *" $1 "*) return 0 ;; esac
  return 1
}
if [ "$mode" != "empignored" ]; then
  idx=1
  while [ "$idx" -lt "${#argv[@]}" ]; do
    a="${argv[$idx]}"
    case "$a" in
      --*=)
        name="${a%%=*}"
        if takes_value_flag "$name"; then
          case "$mode" in
            empnoeq)
              echo "\`$sub\` 的 \`$name\`（第 $((idx + 1)) 个参数）带了等号，等号后面一个字符都没有。" >&2
              echo "等号后面空着不算给了值。" >&2
              ;;
            empnopos)
              echo "\`$sub\` 的 \`$name\` 带了等号，等号后面一个字符都没有。" >&2
              echo "等号后面空着不算给了值：它会变成一个空串一路往下走，直到解值或落盘那一刻才炸，报出来的还不是「没给值」。" >&2
              echo "要么把值补在等号后面（\`$name=<值>\`），要么去掉等号、把值放在下一个词（\`$name <值>\`）。" >&2
              ;;
            *)
              echo "\`$sub\` 的 \`$name\`（第 $((idx + 1)) 个参数）带了等号，等号后面一个字符都没有。" >&2
              echo "等号后面空着不算给了值：它会变成一个空串一路往下走，直到解值或落盘那一刻才炸，报出来的还不是「没给值」。" >&2
              case "$mode" in
                enumnone) ;;
                enumwrong) echo "\`$name\` 认的值：expand / collapse。" >&2 ;;
                *) enum_line "$name" >&2 ;;
              esac
              echo "要么把值补在等号后面（\`$name=<值>\`），要么去掉等号、把值放在下一个词（\`$name <值>\`）。" >&2
              ;;
          esac
          exit 9
        fi
        ;;
    esac
    idx=$((idx + 1))
  done
fi

# ---- 认不出的开关闸 ----
# 归属那一句要和真程序一样，把每个子命令名各自裹一层反引号
owners() {
  case "$1" in
    --timing|--media-log|--media-system|--mem-external|--readout|--readout-system|--transport-log) echo "\`check\`" ;;
    --tol) echo "\`cursor\` / \`drill\`" ;;
    --period) echo "\`collect\` / \`drill\`" ;;
    --lead|--script-out|--timing-out) echo "\`drill\`" ;;
    --product-hover) echo "\`cursor\`" ;;
    --beats) echo "\`compose\`" ;;
    --beats-out|--windows-out) echo "\`collect\` / \`drill\`" ;;
    --evidence-dir) echo "\`check\` / \`drill\`" ;;
    *) echo "" ;;
  esac
}
suggest() {
  case "$1" in
    --seg|--segn|--seggs) echo "--segs" ;;
    *) echo "" ;;
  esac
}
if [ "$mode" != "unkignored" ]; then
  KNOWN=" $(known_flags "$sub") "
  idx=1
  while [ "$idx" -lt "${#argv[@]}" ]; do
    a="${argv[$idx]}"
    if [ "$mode" = "unknoeq" ]; then name="$a"; else name="${a%%=*}"; fi
    case "$name" in
      --*)
        bad=0
        case "$KNOWN" in
          *" $name "*) [ "$mode" = "unkall" ] && bad=1 ;;
          *) bad=1 ;;
        esac
        if [ "$bad" = "1" ]; then
          case "$mode" in
            unkdang)
              echo "\`$name\` 后面没跟值：要么给一个值（\`$name <值>\`，或 \`$name=<值>\`），要么整个去掉" >&2
              ;;
            unkowner|unknear)
              echo "\`$sub\` 不认识的开关 \`$name\`。" >&2
              echo "它只认：\`$(known_flags "$sub")\`。" >&2
              echo "拼错的开关会被当成「这个开关没给」，整趟按默认值跑。" >&2
              ;;
            *)
              echo "\`$sub\` 不认识的开关 \`$name\`。" >&2
              if [ -z "$(known_flags "$sub")" ]; then
                echo "它什么都不吃，只认 \`-h\` / \`--help\`。" >&2
              else
                echo "它只认：\`$(known_flags "$sub")\`。" >&2
              fi
              prev=""
              [ "$idx" -gt 0 ] && prev="${argv[$((idx - 1))]}"
              if [ -n "$prev" ] && is_value_flag "$prev"; then
                echo "\`$prev\` 在等一个值，\`$name\` 就被当成了那个值。要是路径真以 \`--\` 开头，写成 \`$prev=…\` 这种带等号的形式。" >&2
              elif [ -n "$(owners "$name")" ]; then
                echo "\`$name\` 是 $(owners "$name") 的开关，\`$sub\` 不吃它。" >&2
              elif [ -n "$(suggest "$name")" ]; then
                echo "最接近的是 \`$(suggest "$name")\`。一个字母之差就会被当成「这个开关没给」，整趟按默认值跑。" >&2
              else
                echo "拼错的开关会被当成「这个开关没给」，整趟按默认值跑，事后只能从结果倒着猜。" >&2
              fi
              ;;
          esac
          exit 9
        fi
        ;;
    esac
    idx=$((idx + 1))
  done
fi

# ---- 值的位置上站着另一个开关闸 ----
# `arg_value` 只认位置，于是 `--rect --segs expand` 里 `--segs` 成了 `--rect` 的值，
# 后面真正的裸词 `expand` 反倒成了被点名的那个。闸要排在重复闸前面（两个开关挨着时先骂没跟值）。
# （VALUE_LIST 与 takes_value_flag 在「等号后面空着」那道闸前已经定义，两处同一份名单。）
if [ "$mode" != "valignored" ]; then
  idx=1
  while [ "$idx" -lt "${#argv[@]}" ]; do
    a="${argv[$idx]}"
    case "$a" in
      --*) ;;
      *)
        idx=$((idx + 1))
        continue
        ;;
    esac
    case "$a" in *=*) idx=$((idx + 1)); continue ;; esac
    takes_value_flag "$a" || { idx=$((idx + 1)); continue; }
    nxt="${argv[$((idx + 1))]:-}"
    case "$nxt" in
      --*)
        case "$mode" in
          valnoecho) echo "\`$sub\` 的 \`$a\` 在等一个值。" >&2 ;;
          valnoeq)
            echo "\`$sub\` 的 \`$a\`（第 $((idx + 1)) 个参数）在等一个值，可后面紧跟的是开关 \`$nxt\`（第 $((idx + 2)) 个参数）。" >&2
            echo "开关不能当值：\`$nxt\` 被当成了 \`$a\` 的值，\`$nxt\` 这一趟等于没给。" >&2
            ;;
          *)
            echo "\`$sub\` 的 \`$a\`（第 $((idx + 1)) 个参数）在等一个值，可后面紧跟的是开关 \`$nxt\`（第 $((idx + 2)) 个参数）。" >&2
            echo "开关不能当值：\`$nxt\` 被当成了 \`$a\` 的值，\`$nxt\` 这一趟等于没给。" >&2
            echo "要是值真以 \`--\` 开头，写成 \`$a=<值>\` 这种带等号的形式。" >&2
            ;;
        esac
        exit 9
        ;;
    esac
    idx=$((idx + 1))
  done
fi

# ---- 重复取值开关闸 ----
# 取值开关只读第一份，第二份起被静默丢掉。闸要跟真程序一样点名两处位置与两份值。
dup_val() {
  local a="${argv[$1]}"
  case "$a" in
    *=*) printf '%s' "${a#*=}" ;;
    *) printf '%s' "${argv[$(( $1 + 1 ))]:-（后面没跟值）}" ;;
  esac
}
if [ "$mode" != "dupignored" ]; then
  seen=" "
  idx=1
  while [ "$idx" -lt "${#argv[@]}" ]; do
    name="${argv[$idx]%%=*}"
    case " $VALUE_LIST " in
      *" $name "*)
        case "$seen" in
          *" $name:"*)
            first="${seen##* $name:}"
            first="${first%% *}"
            if [ "$mode" = "dupnoeq" ]; then
              echo "\`$sub\` 的 \`$name\` 给了两遍。" >&2
            else
              echo "\`$sub\` 的 \`$name\` 给了两遍（第 $((first + 1)) 个、第 $((idx + 1)) 个参数）。" >&2
              echo "只有第一份会被读（$(dup_val "$first")），第二份（$(dup_val "$idx")）会被静默丢掉。只留一份再跑。" >&2
            fi
            exit 9
            ;;
        esac
        seen="$seen$name:$idx "
        ;;
    esac
    idx=$((idx + 1))
  done
fi

# ---- 多出来的位置参数闸 ----
# 只拦完全不收位置参数的五个：check 吃项名、screen 自己拦，两边都不归这道管。
# （`takes_value_flag` 在上面「值的位置」那道闸里已经定义过，两处同一份名单。）
is_rect() {
  local s="$1" p
  [ "$(printf '%s' "$s" | awk -F, '{print NF}')" = "4" ] || return 1
  for p in $(printf '%s' "$s" | tr ',' ' '); do
    case "$p" in ''|*[!0-9-]*) return 1 ;; esac
  done
  return 0
}
if [ "$mode" != "posignored" ]; then
  case " collect compose cursor drill script " in
    *" $sub "*)
      idx=1
      while [ "$idx" -lt "${#argv[@]}" ]; do
        a="${argv[$idx]}"
        case "$a" in
          --*)
            takes=0
            if takes_value_flag "${a%%=*}"; then
              case "$a" in
                *=*) [ "$mode" = "posnoeq" ] && takes=1 ;;
                *) takes=1 ;;
              esac
            fi
            idx=$((idx + takes + 1))
            continue
            ;;
        esac
        if [ "$mode" = "posnonote" ]; then
          echo "\`$sub\` 不吃位置参数：第 $((idx + 1)) 个参数 \`$a\` 没有归属，会被静默忽略。" >&2
        else
          echo "\`$sub\` 不吃位置参数：第 $((idx + 1)) 个参数 \`$a\` 没有归属，会被静默忽略。" >&2
          prev=""
          [ "$idx" -ge 2 ] && eval 'prev=${argv[idx-1]}'
          if [ "$prev" = "--i-approve-desktop-takeover" ]; then
            echo "它前面那个 \`--i-approve-desktop-takeover\` 也不吃值：这个开关没有值，只认原样那一个词。" >&2
          elif is_rect "$a"; then
            echo "它看起来是个矩形，大概漏写了开关名：\`--rect $a\`。" >&2
          fi
          flags=$(known_flags "$sub" | tr ' ' '\n' | grep -v '^--i-approve-desktop-takeover$' | tr '\n' ' ' | sed 's/ *$//')
          echo "\`$sub\` 的值只能跟在开关后面，它认：$flags。" >&2
        fi
        exit 9
      done
      ;;
  esac
fi

if [ "$sub" = "screen" ]; then
  echo "没取到屏矩形" >&2
  exit 2
fi

if [ "$sub" = "check" ]; then
  # 项名照旧只认 a b c d m t h all：与真程序一致，Z5 才能分清「位置闸」与「项名校验」。
  items=""
  for a in "${argv[@]:1}"; do
    case "$a" in --*) break ;; *) items="$items $a" ;; esac
  done
  for it in $(printf '%s' "$items" | tr ',' ' '); do
    case " a b c d m t h all " in
      *" $it "*) ;;
      *)
        echo "不认识的项 \`$it\`（只认 a / b / c / d / m / t / h / all）" >&2
        exit 9
        ;;
    esac
  done
  echo "这一项只有 Windows 上才有取证能力（抓帧 / 枚举窗口 / 读系统读数）。" >&2
  exit 2
fi

# ---- 矩形 ----
# good 模式必须跟真程序一致：解不开就退 2 并说清要四个数。否则「等号写法过得去」那条断言
# 会被假 exe 用 0 混过去，冒烟绿着而真程序其实退 2。
if has_flag --rect "$@"; then
  r=$(val --rect "$@")
  if ! is_rect "$r"; then
    echo "--rect \`$r\` 解不开：矩形要四个数 \`x,y,w,h\`，实得 \"$r\"" >&2
    exit 2
  fi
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

# ---- 采样周期 ----
# 真程序在 `--period` 解完就拦，排在读脚本、取屏、生成、建证据目录之前；上一版把它留在库层，
# `collect` 先读脚本 → 「读不了」把参数错整个遮住。假 exe 的坏法就照这个顺序造。
if [ "$mode" != "periodnone" ] && has_flag --period "$@"; then
  p=$(val --period "$@")
  if [ "$mode" = "periodlate" ]; then
    sp=$(val --script "$@")
    if [ -n "$sp" ] && [ ! -f "$sp" ]; then
      echo "读不了 \`$sp\`：No such file or directory (os error 2)" >&2
    fi
    ev0=$(val --evidence-dir "$@")
    [ -n "$ev0" ] && mkdir -p "$ev0"
    [ "$sub" = "drill" ] && echo "坐标框架：现场生成，没给 \`--screen\`，自动取屏也取不到" >&2
  fi
  case "$p" in
    ''|*[!0-9]*)
      echo "--period \`$p\` 不是非负整数：invalid digit found in string" >&2
      exit 9
      ;;
  esac
  if [ "$mode" = "periodwide" ]; then
    if [ "$p" -lt 1 ] || [ "$p" -gt 1000 ]; then
      echo "--period \`$p\` 出了区间 1…1000：采样周期越界" >&2
      exit 9
    fi
  elif [ "$p" -lt 5 ] || [ "$p" -gt 1000 ]; then
    echo "--period \`$p\` 出了区间 5…1000：比 5 ms 还密，Windows 默认定时器（15.6 ms 一拍）排不开，只会整段迟到；比 1000 ms 还疏，展开曲线只剩几拍，「到宽 480 用了多久」就没有分辨率了" >&2
    exit 9
  fi
fi

# ---- 提前量 ----
# 真程序：区间 = 一个采样周期 + 100 … 60000；顶到 u64 上沿不许 panic（历史上 rc=101）。
# 坏法照这三种造：不拦（退回 drill 分支）、自己先崩（101）、区间写宽。
if [ "$mode" != "leadnone" ] && has_flag --lead "$@"; then
  l=$(val --lead "$@")
  case "$l" in
    ''|*[!0-9]*) echo "--lead \`$l\` 不是非负整数：invalid digit found in string" >&2; exit 9 ;;
  esac
  if [ "$mode" = "leadpanic" ]; then
    echo "thread 'main' panicked at tools/qa/verify-rig/src/collect.rs:159:20：" >&2
    echo "attempt to add with overflow" >&2
    exit 101
  fi
  pp=25
  has_flag --period "$@" && pp=$(val --period "$@")
  lo=$((pp + 100))
  hi=60000
  if [ "$mode" = "leadwide" ]; then lo=1; hi=1000000; fi
  # 20 位的 u64 上沿塞不进 bash 的算术：按位数先判「太长」，再谈区间。
  if [ ${#l} -gt 5 ]; then
    echo "--lead \`$l\` 出了区间 $lo…$hi：提前量只管「开跑前还要等多一会儿」，一分钟以后才开始采，「刚打开的那一下」早过去了；真要卡某个时刻再跑是另一件事，别拿提前量凑" >&2
    exit 9
  fi
  lv=$((10#$l))
  if [ "$lv" -lt "$lo" ]; then
    echo "--lead \`$l\` 出了区间 $lo…$hi：提前量要比一个采样周期（$pp ms）再多 100 ms，否则驱动还没把光标摆好、第一拍就已经到期，真机上只会报「迟到超过两拍」，看不出是提前量给小了" >&2
    exit 9
  fi
  if [ "$lv" -gt "$hi" ]; then
    echo "--lead \`$l\` 出了区间 $lo…$hi：提前量只管「开跑前还要等多一会儿」，一分钟以后才开始采，「刚打开的那一下」早过去了；真要卡某个时刻再跑是另一件事，别拿提前量凑" >&2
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

if [ "$sub" = "collect" ]; then
  # 无参数：真程序退 9 并打用法（用法里写着上限是量出来的：1.14 s / 90 MB）。
  if [ "$#" -le 1 ]; then
    echo "规模       一张计划最多排 2,000,000 步。这个数是量出来的：排满 2,000,000 步要 1.14 s、峰值 90 MB（约 47 B/步）" >&2
    exit 9
  fi
  # 规模上限：真程序在铺网格之前按「段长 ÷ 周期」算步数，超 2,000,000 当场退 2。
  # 坏法四种：不拦（照排）、拦了但把上限数写错、拦了但点名第一段（第一段自己没超）、
  # 拦了但只报步数不报内存（第一百三十一批：四百万步对人是没有量感的）。
  if [ "$mode" = "scaleno" ]; then
    echo "这一台不是 Windows：没有 SetCursorPos，驱动不了真光标。计划已解出并校验过（1 段 / 4000001 步）；要采就去隔离的那台 Windows 上跑，离线那一半用 \`cursor\`。" >&2
    exit 2
  fi
  if [ "$mode" = "scalebig" ]; then
    echo "编不出时间表：段 \`expand\` 一个人就要 2000001 拍（5 ms 一拍、10000000 ms 一段），整张计划要排 4000004 步，超过上限 999999999 步：整张计划先在内存里排完才开跑；把 \`--period\` 放疏或缩短段长再试" >&2
    exit 2
  fi
  # 绿分支也得跟真程序一致：AF1 靠的正是这道规模闸，假 exe 不算就等于把那条断言架空了。
  sp=$(val --script "$@")
  pp=25
  has_flag --period "$@" && pp=$(val --period "$@")
  nsegs=0
  steps_n=0
  need=0
  first=""
  first_grid=0
  first_span=0
  if [ -n "$sp" ] && [ -f "$sp" ] && [ "$pp" -gt 0 ]; then
    parsed=$(awk -F'[\t ]+' -v period="$pp" -v cap=2000000 -v offmode="$mode" '
      /^#/ || NF == 0 { next }
      {
        seg = ""; t = ""
        for (i = 1; i <= NF; i++) {
          if ($i ~ /^seg=/) seg = substr($i, 5)
          else if ($i ~ /^t=/) t = substr($i, 3)
        }
        if (seg == "" || t == "") next
        cnt[seg]++
        if (!(seg in mn) || t + 0 < mn[seg]) mn[seg] = t + 0
        if (!(seg in mx) || t + 0 > mx[seg]) mx[seg] = t + 0
        if (!(seg in seen)) { seen[seg] = 1; order[++n] = seg }
      }
      END {
        steps = 0
        need = 0
        off = ""; og = 0; os = 0; oc = 0
        for (i = 1; i <= n; i++) {
          s = order[i]
          span = mx[s] - mn[s]
          grid = int(span / period) + 1
          steps += 2 * grid - 1
          need += 2 * grid + cnt[s]
          if (i == 1) { f = s; fg = grid; fs = span }
          if (off == "" && need > cap) { off = s; og = grid; os = span; oc = need }
        }
        if (off != "" && offmode == "scalefirst") { off = f; og = fg; os = fs }
        printf "%d %d %d %s %d %d %s %d %d %d\n", n, steps, need, f, fg, fs, off, og, os, oc
      }' "$sp")
    nsegs=$(echo "$parsed" | cut -d' ' -f1)
    steps_n=$(echo "$parsed" | cut -d' ' -f2)
    need=$(echo "$parsed" | cut -d' ' -f3)
    first=$(echo "$parsed" | cut -d' ' -f4)
    first_grid=$(echo "$parsed" | cut -d' ' -f5)
    first_span=$(echo "$parsed" | cut -d' ' -f6)
    over_seg=$(echo "$parsed" | cut -d' ' -f7)
    over_grid=$(echo "$parsed" | cut -d' ' -f8)
    over_span=$(echo "$parsed" | cut -d' ' -f9)
    over_cum=$(echo "$parsed" | cut -d' ' -f10)
  fi
  if [ "${over_cum:-0}" -gt 2000000 ]; then
    mb=$(( (over_cum * 47 + 524288) / 1048576 ))
    if [ "$mode" = "scalenomb" ]; then
      echo "编不出时间表：段 \`$over_seg\` 一个人就要 $over_grid 拍（$pp ms 一拍、$over_span ms 一段），整张计划要排 $over_cum 步，超过上限 2000000 步：整张计划先在内存里排完才开跑，再多就不是量宽、而是量内存了；把 \`--period\` 放疏或缩短段长再试" >&2
    else
      echo "编不出时间表：段 \`$over_seg\` 一个人就要 $over_grid 拍（$pp ms 一拍、$over_span ms 一段），整张计划要排 $over_cum 步、按实测约 47 B 一步折合约 $mb MB，超过上限 2000000 步（同样折合约 90 MB）：整张计划先在内存里排完才开跑，再多就不是量宽、而是量内存了；把 \`--period\` 放疏或缩短段长再试" >&2
    fi
    exit 2
  fi
  echo "这一台不是 Windows：没有 SetCursorPos，驱动不了真光标。计划已解出并校验过（${nsegs:-2} 段 / ${steps_n:-100} 步）；要采就去隔离的那台 Windows 上跑，离线那一半用 \`cursor\`。" >&2
  exit 2
fi

if [ "$sub" = "drill" ]; then
  # 无参数：真程序退 9 并打用法（用法里写着现场生成到底排多少步）。
  if [ "$#" -le 1 ]; then
    echo "规模        现场生成只有四段：25 ms 周期 359 步、5 ms 周期 1,756 步（实测）；给了 \`--script\` 就按那份的段长 ÷ \`--period\` 排" >&2
    exit 9
  fi
  ev=$(val --evidence-dir "$@")
  if [ -n "$ev" ]; then
    mkdir -p "$ev" && printf 'T0=864 +0 move\n' >"$ev/script.txt"
  fi
  echo "这一台不是 Windows：没有 SetCursorPos，演练跑不了。" >&2
  exit 2
fi

if [ "$sub" = "cursor" ]; then
  echo "段 expand（base 18446744073709551615，0 → 520 ms）：几何见证 1 条（enter@0）"
  echo "OK 只算了几何见证；要对账请给 --product-hover（产品 ISLED_HOVER_LOG）" >&2
  exit 0
fi

if [ "$sub" = "script" ] && has_flag --base "$@"; then
  bb=$(val --base "$@")
  # 真程序在这一句上是 checked_add：段长 + 沉降加不动就退 2；上一版在这里 panic（rc 101）。
  if [ ${#bb} -ge 19 ]; then
    echo "生成失败：\`base=\` 太大：段 \`expand\` 走完再留 1500 ms 沉降就超出 64 位刻度，后面接不下去" >&2
    exit 2
  fi
fi

# ---- script 成功 ----
seg_list=$(printf '%s' "$segs" | tr ' ' ',')
if [ "$mode" = "segsloud" ]; then
  # 正文里留着人敲的那份大小写：`--segs EXPAND` 会写出 `seg=EXPAND`，下游按小写匹配就配不上
  body=$(tokens "$raw" | tr '\n' ' ' | sed 's/ *$//')
else
  body="$segs"
fi
emit() {
  printf '# verify-rig script 生成：岛矩形 864,0,192,36；停车侧 %s；段 %s\n' "$park" "$seg_list"
  for s in $body; do
    printf 'seg=%s\tbase=1000\tt=0\tx=624\ty=18\n' "$s"
  done
}
out=$(val --out "$@")
if [ -n "$out" ]; then emit >"$out"; else emit; fi
printf '%s 段 / 1000…9880 绝对毫秒 / 停车侧 %s\n' "$(printf '%s' "$segs" | wc -w | tr -d ' ')" "$park" >&2
exit 0
FAKE_EOF
# 冒烟脚本先查 `-x`：不 chmod，每个模式都会红在「找不到可执行的 verify-rig」上，
# 而那条红谁也拦不住 —— 负控会假装全过。
chmod +x "$TMP/fake"

# 一律在 $TMP 里跑：假 exe 在「闸被拆掉」那些模式下会照着 `--out` 真写文件，
# 在工作目录里跑就会把 `d`、`--weird` 这种相对名字留在仓库根上。
run_smoke() {
  local out="$TMP/last.out"
  ( cd "$TMP" && bash "$SMOKE" -Exe "$TMP/fake" >"$out" 2>&1 )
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

# X 段的两种变异：白名单多写一个、少写一个。都得红在指定那条上。
REAL_SRC="$ROOT/tools/qa/verify-rig/src/main.rs"
expect_red_src() { # $1 标签  $2 变异后的 main.rs  $3 必须出现的红行片段
  local tag="$1" src="$2" needle="$3"
  if ( cd "$TMP" && FAKE_ARG_MODE=good bash "$SMOKE" -Exe "$TMP/fake" -Src "$src" >"$TMP/mut.out" 2>&1 ); then
    no "白名单变异「$tag」本该判红，却一路绿"
    return
  fi
  if grep -qF -- "$needle" "$TMP/mut.out"; then
    ok "白名单变异「$tag」→ 红在「$needle」"
  else
    no "白名单变异「$tag」红了，但不是红在「$needle」：$(grep -F 'FAIL' "$TMP/mut.out" | head -2 | tr '\n' ' ')"
  fi
}

expect_green good
expect_red unkignored 'W1 拼错的开关退 9'
expect_red unkdang 'V1 缺值闸不许替它背锅'
expect_red unkowner 'W2 说清它属于谁'
expect_red unknear 'W1 指出最可能是想写哪个'
expect_red unkall 'O --base 不是数退 9'
expect_red unknoeq 'W6 等号写法照旧能用'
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
expect_red dupignored 'Y1 同一个开关给两遍退 9'
expect_red dupnoeq 'Y1 说清被用的是哪份'
expect_red posignored 'Z1 多出来的位置参数退 9'
expect_red posnoeq 'Z3 等号写法不占下一个词'
expect_red posnonote 'Z1 说清它大概漏写了开关名'
expect_red valignored 'AA1 值的位置上站着开关退 9'
expect_red valnoecho 'AA1 点名是哪个开关、第几个参数'
expect_red valnoeq 'AA1 给等号退路'
expect_red empignored 'AB1 等号后面空着当场拦下'
expect_red empnoeq 'AB1 给补值那条路'
expect_red empnopos 'AB1 点名是哪个开关、第几个参数'
expect_red appeqignored 'AB6 批准开关带等号当场退 9'
# 闭集开关的「认哪些值」那一行：不给、给歪都得红。
# 注意 enumnone 会同时打红 AC1 与 AC3（两道闸共用一个来源），红在 AC1 那条即可。
expect_red enumnone 'AC1 补回「认哪些值」那一行'
expect_red enumnone 'AC3 缺值时也给段名清单'
expect_red enumwrong 'AC1 四个段名一个不少'
# 采样周期：不拦（退回库层）、拦得太晚（先读文件 / 先建证据目录）、区间写宽，都得红。
expect_red periodnone 'AD1 --period 0 退 9'
expect_red periodnone 'AD2 --period 3 退 9'
expect_red periodlate 'AD1 参数错不许被文件错遮住'
expect_red periodlate 'AD4 参数错却先把证据目录建起来了'
expect_red periodwide 'AD1 点名区间 5…1000'
expect_red periodwide 'AD3 上界外面也点名区间'
# 提前量：不拦、自己先崩、区间写宽，三种都得红在预期那条。
expect_red leadnone 'AE1 --lead u64::MAX 退 9 而不是 panic 101'
expect_red leadpanic 'AE1 不许 panic'
expect_red leadwide 'AE1 点名区间 125…60000（周期 25 时）'
# 规模上限：不拦（照排 400 万步）、上限数写错、只说步数不说内存，都得红在预期那条。
expect_red scaleno 'AF1 说了超上限'
expect_red scalebig 'AF1 把上限数写出来'
expect_red scalefirst 'AF5 点名把它推过去的那一段'
expect_red scalenomb 'AF1 把步数折成内存量级'

# 变异体一：screen 的白名单里塞一个它从不读的开关（「多写」那个方向）
# 按正则整条替换，不看 rustfmt 怎么折行 —— 上一版写死了单行格式，被 rustfmt 拆行后
# 变异没造出来、负控却绿了，白跑一趟。
cp "$REAL_SRC" "$TMP/xdead.rs"
if python3 - "$TMP/xdead.rs" <<'PY_MUT'
import re, sys, pathlib
p = pathlib.Path(sys.argv[1])
t = p.read_text()
new, n = re.subn(r'\(\s*"screen"\s*,\s*&\[[^\]]*\]\s*\)', '("screen", &["--dead-flag"])', t, count=1)
assert n == 1, "找不到 screen 那条白名单"
p.write_text(new)
PY_MUT
then
  expect_red_src 多写一个 "$TMP/xdead.rs" '多写了没人读的开关'
else
  no '变异体「多写一个」没造出来（源码格式变了？）'
fi

# 变异体二：cursor 的白名单漏掉它真读的 --tol（「少写」那个方向）
cp "$REAL_SRC" "$TMP/xgap.rs"
if python3 - "$TMP/xgap.rs" <<'PY_MUT'
import re, sys, pathlib
p = pathlib.Path(sys.argv[1])
t = p.read_text()
m = re.search(r'(\(\s*"cursor"\s*,\s*&\[)([^\]]*)(\])', t)
assert m, "找不到 cursor 那条白名单"
inner = m.group(2)
assert '"--tol"' in inner, "cursor 的白名单里没有 --tol"
inner = inner.replace('"--tol", ', "").replace(', "--tol"', "")
t = t[:m.start()] + m.group(1) + inner + m.group(3) + t[m.end():]
p.write_text(t)
PY_MUT
then
  expect_red_src 少写一个 "$TMP/xgap.rs" '真吃的开关没登记白名单'
else
  no '变异体「少写一个」没造出来（源码格式变了？）'
fi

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
