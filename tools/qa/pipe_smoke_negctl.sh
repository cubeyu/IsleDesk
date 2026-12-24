#!/usr/bin/env bash
# pipe_smoke.sh 的负控：拿假 exe 把坏的「被截断」形态喂进去，看它是不是都判红。
#
# 为什么要有这一份：pipe_smoke.sh 正常只看到一种输出（截断之后 rc=0、stderr 干净）。
# 只有这一种样本，断言删掉也照样绿。这里逐条造出「写失败就退 101」「rc=0 但往 stderr
# 吐 panic」「截断前后总共只吐一行」这三种坏法，外加一个「本来就该绿」的对照和缺 exe。
#
# 用法：bash tools/qa/pipe_smoke_negctl.sh
# 退出码：0 全过；1 有断言不过。
set -u

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

pass=0
fail=0
ok() { pass=$((pass + 1)); printf 'ok    %s\n' "$1"; }
bad() { fail=$((fail + 1)); printf 'FAIL  %s\n' "$1"; }

# 造一个假 verify-rig：$1 名字，$2 脚本正文（`#!/usr/bin/env bash` 之后的部分）
mk() {
  local name=$1 body=$2
  local p="$TMP/$name/verify-rig"
  mkdir -p "$TMP/$name"
  {
    echo '#!/usr/bin/env bash'
    printf '%s\n' "$body"
  } >"$p"
  chmod +x "$p"
  printf '%s' "$p"
}

# 跑一次，$1 期望（red / green），$2 假 exe，$3 说明；$4 可选：必须出现的报错关键词
expect() {
  local want=$1 exe=$2 label=$3 want_word=${4:-}
  local log="$TMP/run.txt"
  bash "$ROOT/tools/qa/pipe_smoke.sh" -Exe "$exe" >"$log" 2>&1
  local rc=$?
  if [ "$want" = red ]; then
    if [ "$rc" -ne 0 ]; then ok "$label 判红"; else bad "$label 应判红，实际 RC=0"; fi
    if [ -n "$want_word" ]; then
      if grep -qF "$want_word" "$log"; then
        ok "$label 报出了「$want_word」"
      else
        bad "$label 没报出「$want_word」（断言指错了地方）"
        sed -n '1,6p' "$log" | sed 's/^/      /'
      fi
    fi
  else
    if [ "$rc" -eq 0 ]; then ok "$label 判绿"; else bad "$label 应判绿，实际 RC=$rc"; fi
  fi
}

# 干净对照：只吐六行就正常收场 —— 管道关不关都写不着，必须判绿。
# 六行是因为 pipe_smoke 最宽的一趟要 `head -5`。
expect green "$(mk good 'printf "a\nb\nc\nd\ne\nf\n"')" '只吐六行便收场' ''

# 坏法一：写失败就退 101（老 `println!` 的行为）。`trap "" PIPE` 让 printf 报错而不是被信号杀掉。
expect red "$(mk panic101 'trap "" PIPE
i=0
while :; do
  i=$((i + 1))
  printf "line %s\n" "$i" || exit 101
done')" '写失败退 101' '退出码 101'

# 坏法二：rc 是 0，但往 stderr 吐了 panic 那句话 —— 退出码看着对，人看着以为崩了。
expect red "$(mk noisypanic 'printf "a\nb\nc\n"
printf "thread main panicked at stdio.rs: failed printing to stdout: Broken pipe (os error 32)\n" >&2')" 'rc=0 但 stderr 有 panic' 'stderr 出现 panic 痕迹'

# 坏法三：截断前后总共只吐一行 —— 被关掉之前该打的那几行也没了。
expect red "$(mk oneline 'printf "only one line\n"')" '总共只吐一行' '取出 1 行，期望 5'

# 缺 exe：脚本自己要报「找不到」并退 1，不许当成「全过」。
expect red "$TMP/no-such-exe" 'exe 不存在' '找不到可执行的 verify-rig'

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
