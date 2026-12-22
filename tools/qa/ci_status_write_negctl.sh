#!/usr/bin/env bash
# ci_status_write.sh 的负控：把 `gh` 换成假货，逐条验「内容一样不写、不一样按当前 sha 写、sha 过期重读重试」。
#
# 为什么必须验这一层：这份脚本守着 CI 结论的唯一出口。它要是静默返 0，
# 流水线红成什么样都会被记成「上一次的结论」，等于把红绿指示器拔掉。
# 假 gh 记录每一次 PUT（含失败的），所以断言能落到「写了几次、带的是哪个 sha、内容是不是本地那份字节」。
#
# 用法：bash tools/qa/ci_status_write_negctl.sh
# 退出码：0 全部符合预期；1 有哪条不符。
set -u

HERE=$(cd "$(dirname "$0")" && pwd)
SRC="$HERE/ci_status_write.sh"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

pass=0
fail=0

say_ok() { echo "  pass  $1"; pass=$((pass + 1)); }
say_bad() {
  echo "  FAIL  $1"
  fail=$((fail + 1))
}
check() { # check <说明> <条件命令已经求值的结果 0/1>
  if [ "$2" -eq 0 ]; then say_ok "$1"; else say_bad "$1"; fi
}

# ---- 假 gh ----------------------------------------------------------------
# 只认两种调用：读 contents（GET）与写 contents（-X PUT）。
# 行为由 $STATE 下的文件驱动：
#   read.json         GET 时原样吐出的 JSON
#   read_rc           非 0 时读失败，stderr 用 read_err
#   read_fail_left    还要失败几次（每次减 1，写回文件）
#   put_fail_left     还要失败几次
#   puts.log          每次 PUT 追加一行：attempt=<n> sha=<sha|-> file=<blob 解码后的 sha256> msg=<信息>
mkdir -p "$WORK/bin"
cat > "$WORK/bin/gh" <<'FAKE'
#!/usr/bin/env bash
set -u
STATE=${FAKE_STATE:?}
n=$(cat "$STATE/put_n" 2>/dev/null || echo 0)
is_put=0
for a in "$@"; do [ "$a" = "PUT" ] && is_put=1; done

if [ "$is_put" -eq 0 ]; then
  left=$(cat "$STATE/read_fail_left" 2>/dev/null || echo 0)
  if [ "$left" -gt 0 ]; then
    echo $((left - 1)) > "$STATE/read_fail_left"
    cat "$STATE/read_err" >&2
    exit 1
  fi
  rc=$(cat "$STATE/read_rc" 2>/dev/null || echo 0)
  if [ "$rc" -ne 0 ]; then
    cat "$STATE/read_err" >&2
    exit "$rc"
  fi
  cat "$STATE/read.json"
  exit 0
fi

# PUT：把 -f 的值抠出来
sha="-"
content=""
msg=""
branch=""
while [ $# -gt 0 ]; do
  case "$1" in
    -f)
      kv=$2
      case "$kv" in
        sha=*) sha=${kv#sha=} ;;
        content=*) content=${kv#content=} ;;
        message=*) msg=${kv#message=} ;;
        branch=*) branch=${kv#branch=} ;;
      esac
      shift 2
      ;;
    *) shift ;;
  esac
done
sum=$(printf '%s' "$content" | base64 -d 2>/dev/null | sha256sum | cut -d' ' -f1)
n=$((n + 1))
echo "$n" > "$STATE/put_n"
echo "attempt=$n sha=$sha file=$sum msg=$msg branch=$branch" >> "$STATE/puts.log"
left=$(cat "$STATE/put_fail_left" 2>/dev/null || echo 0)
if [ "$left" -gt 0 ]; then
  echo $((left - 1)) > "$STATE/put_fail_left"
  cat "$STATE/put_err" >&2
  exit 1
fi
printf '{"commit":{"sha":"deadbeefcafe0000000000000000000000000000"}}'
exit 0
FAKE
chmod +x "$WORK/bin/gh"

setup() { # 每条断言一个干净状态目录
  ST="$WORK/st_$1"
  mkdir -p "$ST"
  echo 0 > "$ST/read_fail_left"
  echo 0 > "$ST/put_fail_left"
  echo "gh: Not Found (HTTP 404)" > "$ST/read_err"
  echo "HTTP 409: sha does not match" > "$ST/put_err"
  echo '{"sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","content":""}' > "$ST/read.json"
  echo 0 > "$ST/read_rc"
}

# 把一份文件的内容写成「API 会返回的样子」：base64 每 60 列折行 + 末尾换行。
api_json() { # api_json <本地文件> <sha>
  python3 - "$1" "$2" <<'PY'
import base64, json, sys, textwrap
raw = open(sys.argv[1], "rb").read()
b64 = base64.b64encode(raw).decode()
wrapped = "\n".join(textwrap.wrap(b64, 60)) + "\n"
sys.stdout.write(json.dumps({"sha": sys.argv[2], "content": wrapped}))
PY
}

run() { # run <状态目录> [额外 env...]
  ST_DIR=$1
  shift
  out=$(
    cd "$WORK" &&
      env FAKE_STATE="$ST_DIR" GH="$WORK/bin/gh" \
        CI_STATUS_REPO="cubeyu/IsleDesk" GITHUB_REPOSITORY="" \
        "$@" bash "$SRC" "$FILE" "$MSG" 2>"$ST_DIR/stderr"
  )
  rc=$?
}

FILE="$WORK/status.md"
MSG="ci: 记录本次结果（测试）"
LOCAL_SUM=$(sha256sum "$FILE" 2>/dev/null | cut -d' ' -f1)

echo "[1] 内容与远端一致：不许写"
setup 1
printf '# CI 结果：1\n' > "$FILE"
LOCAL_SUM=$(sha256sum "$FILE" | cut -d' ' -f1)
api_json "$FILE" aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa > "$ST/read.json"
run "$ST"
check "rc=0" "$([ "$rc" -eq 0 ] && echo 0 || echo 1)"
check "提示已是最新" "$(printf '%s' "$out" | grep -q '已是目标内容' && echo 0 || echo 1)"
check "一次 PUT 都没发" "$([ ! -s "$ST/puts.log" ] && echo 0 || echo 1)"

echo "[2] 内容不同：按远端当前 sha 写一次，内容是本地那份字节"
setup 2
printf '# CI 结果：2\n- windows-build: success\n' > "$FILE"
LOCAL_SUM=$(sha256sum "$FILE" | cut -d' ' -f1)
printf '# CI 结果：2\n- windows-build: failure\n' > "$WORK/old.md"
api_json "$WORK/old.md" aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa > "$ST/read.json"
run "$ST"
check "rc=0" "$([ "$rc" -eq 0 ] && echo 0 || echo 1)"
check "报写入" "$(printf '%s' "$out" | grep -q '写入' && echo 0 || echo 1)"
check "只写一次" "$([ "$(wc -l < "$ST/puts.log")" -eq 1 ] && echo 0 || echo 1)"
check "带远端 sha" "$(grep -q 'sha=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa' "$ST/puts.log" && echo 0 || echo 1)"
check "写的是本地字节" "$(grep -q "file=$LOCAL_SUM" "$ST/puts.log" && echo 0 || echo 1)"
check "提交信息原样传" "$(grep -qF "msg=$MSG" "$ST/puts.log" && echo 0 || echo 1)"

echo "[3] 远端还没有这个文件：建，不带 sha"
setup 3
printf '# CI 结果：3\n' > "$FILE"
echo 1 > "$ST/read_rc"
run "$ST"
check "rc=0" "$([ "$rc" -eq 0 ] && echo 0 || echo 1)"
check "PUT 不带 sha" "$(grep -q 'sha=-' "$ST/puts.log" && echo 0 || echo 1)"

echo "[4] 读远端第一次 500：退避后读到，再写"
setup 4
printf '# CI 结果：4\n' > "$FILE"
LOCAL_SUM=$(sha256sum "$FILE" | cut -d' ' -f1)
echo 1 > "$ST/read_fail_left"
echo "HTTP 500: server error" > "$ST/read_err"
api_json "$WORK/old.md" bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb > "$ST/read.json"
run "$ST"
check "rc=0" "$([ "$rc" -eq 0 ] && echo 0 || echo 1)"
check "stderr 记到第 1 次读失败" "$(grep -q '读远端失败（第 1 次）' "$ST/stderr" && echo 0 || echo 1)"
check "仍是稳定的一次写" "$([ "$(wc -l < "$ST/puts.log")" -eq 1 ] && echo 0 || echo 1)"

echo "[5] 写第一次 409（sha 过期）：第二次重读后写成"
setup 5
printf '# CI 结果：5\n' > "$FILE"
LOCAL_SUM=$(sha256sum "$FILE" | cut -d' ' -f1)
api_json "$WORK/old.md" aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa > "$ST/read.json"
echo 1 > "$ST/put_fail_left"
run "$ST"
check "rc=0" "$([ "$rc" -eq 0 ] && echo 0 || echo 1)"
check "共两次 PUT" "$([ "$(wc -l < "$ST/puts.log")" -eq 2 ] && echo 0 || echo 1)"
check "第二次也带 sha（重读过）" "$(grep -c 'sha=aaaaaaaa' "$ST/puts.log" | grep -qx 2 && echo 0 || echo 1)"

echo "[6] 一直 409：三次后判红，不许返 0"
setup 6
printf '# CI 结果：6\n' > "$FILE"
api_json "$WORK/old.md" aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa > "$ST/read.json"
echo 9 > "$ST/put_fail_left"
run "$ST"
check "rc=1" "$([ "$rc" -eq 1 ] && echo 0 || echo 1)"
check "恰好三次" "$([ "$(wc -l < "$ST/puts.log")" -eq 3 ] && echo 0 || echo 1)"
check "报重试用尽" "$(grep -q '重试 3 次仍失败' "$ST/stderr" && echo 0 || echo 1)"

echo "[7] CI_STATUS_MAX_TRY=1：一次就收手"
setup 7
printf '# CI 结果：7\n' > "$FILE"
api_json "$WORK/old.md" aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa > "$ST/read.json"
echo 9 > "$ST/put_fail_left"
run "$ST" CI_STATUS_MAX_TRY=1
check "rc=1" "$([ "$rc" -eq 1 ] && echo 0 || echo 1)"
check "只试一次" "$([ "$(wc -l < "$ST/puts.log")" -eq 1 ] && echo 0 || echo 1)"

echo "[8] 中文 + 折行 base64：内容比对上，不许写"
setup 8
printf '# CI 结果：8\n\n- commit: 123928ce\n- 说明：清单生成器出多步链\n' > "$FILE"
api_json "$FILE" cccccccccccccccccccccccccccccccccccccccc > "$ST/read.json"
run "$ST"
check "rc=0" "$([ "$rc" -eq 0 ] && echo 0 || echo 1)"
check "判为已是最新" "$(printf '%s' "$out" | grep -q '已是目标内容' && echo 0 || echo 1)"
check "没写" "$([ ! -s "$ST/puts.log" ] && echo 0 || echo 1)"

echo "[9] 本地文件不存在：rc=2，不碰远端"
setup 9
FILE="$WORK/nope.md"
run "$ST"
check "rc=2" "$([ "$rc" -eq 2 ] && echo 0 || echo 1)"
check "没写" "$([ ! -s "$ST/puts.log" ] && echo 0 || echo 1)"
FILE="$WORK/status.md"

echo "[10] 缺仓库名：rc=2"
setup 10
printf '# CI 结果：10\n' > "$FILE"
ST_DIR="$ST"
out=$(
  cd "$WORK" &&
    env FAKE_STATE="$ST" GH="$WORK/bin/gh" CI_STATUS_REPO="" GITHUB_REPOSITORY="" \
      bash "$SRC" "$FILE" "$MSG" 2>"$ST/stderr"
)
rc=$?
check "rc=2" "$([ "$rc" -eq 2 ] && echo 0 || echo 1)"
check "报缺仓库名" "$(grep -q '缺 CI_STATUS_REPO' "$ST/stderr" && echo 0 || echo 1)"

echo "[11] MAX_TRY 不是数字：rc=2"
setup 11
run "$ST" CI_STATUS_MAX_TRY=abc
check "rc=2" "$([ "$rc" -eq 2 ] && echo 0 || echo 1)"

echo
echo "---- $pass pass / $fail fail ----"
[ "$fail" -eq 0 ] || exit 1
exit 0
