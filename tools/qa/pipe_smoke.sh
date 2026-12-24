#!/usr/bin/env bash
# verify-rig 的输出被下游关掉（`| head`）时不许报 panic。
#
# 为什么要有这一份：`println!` 写失败就 `panic!`，于是最普通的用法
# `verify-rig --help | head -8` 会以 rc=101 收场（`failed printing to stdout:
# Broken pipe`）。147、148 两批的现场记录里都留着这一条 —— 看起来像程序崩了，
# 其实只是筛行。单测验不到这种情况（它要真起进程、真关管道），所以做成冒烟。
#
# 本脚本只钉三件事：
#   ① 被 `head` 截断之后退出码仍是程序自己的结论码，不是 101；
#   ② 被截断这一趟不许往 stderr 吐 `panicked` / `Broken pipe`；
#   ③ 截断前的几行照常打出来（不是一被截断就整段没了）。
#
# 用法：bash tools/qa/pipe_smoke.sh [-Exe <verify-rig 路径>]
#   -Exe 缺省 target/debug/verify-rig（相对仓库根）。给别的路径是为了负控。
# 退出码：0 全过；1 有断言不过。
set -u

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
EXE="$ROOT/target/debug/verify-rig"
while [ $# -gt 0 ]; do
  case "$1" in
    -Exe|--exe) EXE=${2:-}; shift 2 ;;
    -h|--help) sed -n '2,18p' "$0"; exit 0 ;;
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

# 一趟「截断」：$1 = 说明，$2 = head 取几行，其余 = 传给 exe 的参数。
# 判据：程序退出码 0、恰好取出 $2 行、stderr 里没有 panic 痕迹。
trunc() {
  local what=$1 keep=$2
  shift 2
  local body="$TMP/out.txt" err="$TMP/err.txt"
  set +e
  "$EXE" "$@" 2>"$err" | head -n "$keep" >"$body"
  local rc=${PIPESTATUS[0]}
  set -e
  local lines
  lines=$(wc -l <"$body")
  if [ "$rc" -eq 0 ]; then
    ok "$what：退出码 0"
  else
    bad "$what：退出码 $rc（要求 0；101 = 写管道失败 panic）"
  fi
  if [ "$lines" -eq "$keep" ]; then
    ok "$what：取出 $keep 行"
  else
    bad "$what：取出 $lines 行，期望 $keep"
  fi
  if grep -qiE 'panicked|Broken pipe|failed printing' "$err"; then
    bad "$what：stderr 出现 panic 痕迹"
    sed -n '1,3p' "$err" | sed 's/^/      /'
  else
    ok "$what：stderr 没有 panic 痕迹"
  fi
}

set -e

# ── 用法正文（88 行）截成 1 行 / 5 行 ──────────────────────────────────────
# 先说清这一段的份量：8 KB 上下装得进 64 KB 管道缓冲，老代码（`println!`）在这里
# 也是 rc=0 —— 这三趟拦不住老毛病，只防「被截断就整段消失」这种新坏法。
# 真正带判别力的是下面那份两千拍。
for i in 1 2 3; do
  trunc "--help | head -1（第 $i 趟）" 1 --help
  trunc "--help | head -5（第 $i 趟）" 5 --help
done

# ── --list（18 行）截成 2 行 ───────────────────────────────────────────────
trunc "--list | head -2" 2 --list

# ── 真正的大输出：一份两千拍的采样文本，结论表 + 每段证据行 ───────────────
# 用法正文只有 8 KB 上下，一进管道缓冲就装下了；这份几千行才真会写不动。
SAMPLE="$TMP/big.txt"
{
  printf 'seg=expand\n'
  awk 'BEGIN { for (i = 0; i <= 2000; i++) printf "t=%d\tw=%d\n", i * 25, 192 + (i > 20 ? 288 : i * 14) }'
  printf 'seg=collapse\n'
  awk 'BEGIN { for (i = 0; i <= 2000; i++) printf "t=%d\tw=%d\n", i * 25, 192 + (i < 18 ? (18 - i) * 16 : 0) }'
  printf 'seg=sweep\n'
  printf 't=0\te=enter\nt=80\te=leave\n'
  awk 'BEGIN { for (i = 0; i <= 2000; i++) printf "t=%d\tw=192\n", i * 25 }'
  printf 'seg=blip\n'
  printf 't=0\te=leave\nt=60\te=enter\n'
  awk 'BEGIN { for (i = 0; i <= 2000; i++) printf "t=%d\tw=480\n", i * 25 }'
} >"$SAMPLE"
trunc "check h --timing（两千拍）| head -1" 1 check h --timing "$SAMPLE"
trunc "check h --timing（两千拍）| head -3" 3 check h --timing "$SAMPLE"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
