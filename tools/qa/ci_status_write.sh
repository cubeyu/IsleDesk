#!/usr/bin/env bash
# 把一份本地文件写到 main 上，按「远端当前 blob sha」做乐观并发：
# 内容一样就什么都不做；不一样就带着刚读到的 sha 去提交；sha 过期就重读重试。
#
# 为什么要这样：原来的做法是把事件那个老 SHA 签出、本地 commit、再 git pull --rebase 后推。
# 重跑同一个 run 时，纠正过的内容会被 rebase 当成 patch contents already upstream 丢掉，
# 于是线上那份状态永远停在第一次的结论（run 50985302252 实测：windows=failure 留在 main）。
# 换成 API 写入后没有本地分叉要合，也不存在「推了个空」。
#
# 用法：ci_status_write.sh <本地文件> <提交信息>
# 环境变量：
#   CI_STATUS_REPO     默认 $GITHUB_REPOSITORY
#   CI_STATUS_BRANCH   默认 main
#   CI_STATUS_MAX_TRY  默认 3（每次重试都重读远端 sha）
#   GH                 默认 gh（负控里换成假 gh）
# 退出码：0 已是最新或写入成功；1 重试用尽仍失败；2 用法/环境问题。
set -u

if [ $# -lt 2 ]; then
  echo "用法: $0 <本地文件> <提交信息>" >&2
  exit 2
fi
FILE=$1
MSG=$2
GH=${GH:-gh}
REPO=${CI_STATUS_REPO:-${GITHUB_REPOSITORY:-}}
BRANCH=${CI_STATUS_BRANCH:-main}
MAX_TRY=${CI_STATUS_MAX_TRY:-3}

if [ ! -f "$FILE" ]; then
  echo "ci_status_write: 没有这个文件：$FILE" >&2
  exit 2
fi
if [ -z "$REPO" ]; then
  echo "ci_status_write: 缺 CI_STATUS_REPO 或 GITHUB_REPOSITORY" >&2
  exit 2
fi
case "$MAX_TRY" in
  ''|*[!0-9]*)
    echo "ci_status_write: CI_STATUS_MAX_TRY 必须是正整数，拿到「$MAX_TRY」" >&2
    exit 2
    ;;
esac
if [ "$MAX_TRY" -lt 1 ]; then
  echo "ci_status_write: CI_STATUS_MAX_TRY 必须 ≥ 1，拿到 $MAX_TRY" >&2
  exit 2
fi

API="repos/$REPO/contents/$FILE"
try=1
while [ "$try" -le "$MAX_TRY" ]; do
  err=$(mktemp)
  json=$("$GH" api "$API?ref=$BRANCH" 2>"$err")
  rc=$?
  cur_sha=""
  verdict="absent"
  if [ "$rc" -ne 0 ]; then
    if grep -q 'Not Found' "$err"; then
      # 文件还不存在：建它，不带 sha。
      cur_sha=""
      verdict="absent"
    else
      echo "ci_status_write: 读远端失败（第 $try 次）：$(tr '\n' ' ' <"$err" | cut -c1-200)" >&2
      rm -f "$err"
      try=$((try + 1))
      [ "$try" -le "$MAX_TRY" ] && sleep 1
      continue
    fi
  else
    out=$(printf '%s' "$json" | python3 -c '
import base64, json, sys
d = json.load(sys.stdin)
local = open(sys.argv[1], "rb").read()
remote = base64.b64decode(d.get("content") or b"")
sys.stdout.write((d.get("sha") or "-") + "\t" + ("same" if remote == local else "diff"))
' "$FILE")
    if [ -z "$out" ]; then
      echo "ci_status_write: 远端返回解析不了（第 $try 次），当读失败处理" >&2
      rm -f "$err"
      try=$((try + 1))
      [ "$try" -le "$MAX_TRY" ] && sleep 1
      continue
    fi
    cur_sha=${out%%$'\t'*}
    verdict=${out##*$'\t'}
  fi
  rm -f "$err"

  if [ "$verdict" = "same" ]; then
    echo "ci_status_write: $FILE 已是目标内容（blob $cur_sha），跳过"
    exit 0
  fi

  b64=$(base64 -w 0 "$FILE" 2>/dev/null || base64 "$FILE" | tr -d '\n')
  perr=$(mktemp)
  if [ -n "$cur_sha" ]; then
    resp=$("$GH" api -X PUT "$API" \
      -f "message=$MSG" -f "content=$b64" -f "sha=$cur_sha" -f "branch=$BRANCH" 2>"$perr")
    prc=$?
  else
    resp=$("$GH" api -X PUT "$API" \
      -f "message=$MSG" -f "content=$b64" -f "branch=$BRANCH" 2>"$perr")
    prc=$?
  fi
  if [ "$prc" -eq 0 ]; then
    newsha=$(printf '%s' "$resp" | python3 -c '
import json, sys
d = json.load(sys.stdin)
print(((d.get("commit") or {}).get("sha") or "-")[:8])
')
    echo "ci_status_write: $FILE 写入（$verdict，旧 blob ${cur_sha:--} → 提交 $newsha）"
    rm -f "$perr"
    exit 0
  fi
  echo "ci_status_write: 写远端失败（第 $try 次）：$(tr '\n' ' ' <"$perr" | cut -c1-200)" >&2
  rm -f "$perr"
  try=$((try + 1))
  [ "$try" -le "$MAX_TRY" ] && sleep 1
done

echo "ci_status_write: 重试 $MAX_TRY 次仍失败，放弃" >&2
exit 1
