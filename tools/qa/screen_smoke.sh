#!/usr/bin/env bash
# verify-rig screen 的 Linux 冒烟：非 Windows 上必须退 2，且三行固定结构齐全。
#
# 为什么要有这一份：第一百一十三批让 probe() 在非 Windows 上返回「取不到」，
# 第一百一十四批把这句「取不到」做成了 screen 子命令。单测只验 report() 这个纯函数，
# 验不到 main.rs 的退出码。若有人把非 Windows 的 probe() 改成「编一个 1920x1080」，
# 单测照旧全绿（它只断言 why 非空），而 screen 会退 0 —— 那等于在没有屏的系统上
# 报出一块不存在的屏。这一步就是拦这个：Linux 上退出码必须恰为 2。
#
# 用法：bash tools/qa/screen_smoke.sh [-Exe <verify-rig 路径>]
#   -Exe 缺省 target/debug/verify-rig（相对仓库根）。给别的路径是为了负控。
# 退出码：0 全过；1 有断言不过。
set -u

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
EXE="$ROOT/target/debug/verify-rig"
while [ $# -gt 0 ]; do
  case "$1" in
    -Exe|--exe) EXE=${2:-}; shift 2 ;;
    -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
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

OUT=$(mktemp)
trap 'rm -f "$OUT"' EXIT

set +e
"$EXE" screen >"$OUT" 2>&1
rc=$?

printf '退出码 %s，输出：\n' "$rc"
cat "$OUT"

lines=$(wc -l <"$OUT" | tr -d ' ')
if [ "$rc" -eq 2 ]; then ok '非 Windows 上退 2'; else bad "非 Windows 上应退 2，实际 $rc"; fi
if [ "$lines" -eq 3 ]; then ok '输出恰 3 行'; else bad "输出应恰 3 行，实际 $lines"; fi

l1=$(sed -n 1p "$OUT")
l2=$(sed -n 2p "$OUT")
l3=$(sed -n 3p "$OUT")
if [ "$l1" = '没取到屏矩形' ]; then ok '第一行是「没取到屏矩形」'; else bad "第一行应为「没取到屏矩形」，实际「$l1」"; fi
case "$l2" in
  '原因：'*'非 Windows'*) ok '第二行给的是原因，且点明非 Windows' ;;
  *) bad "第二行应含「原因：」与「非 Windows」，实际「$l2」" ;;
esac
case "$l3" in
  *'--screen'*) ok '第三行给了退路（--screen）' ;;
  *) bad "第三行应含退路 --screen，实际「$l3」" ;;
esac

printf '\n---- %s pass / %s fail ----\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
