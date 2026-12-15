#!/usr/bin/env bash
# 构建 cdylib、编译并链接 C smoke 程序、运行，最后做头文件多标准语法检查。
# 脚本位于 crates/isle-abi/tools/c-smoke/，由此定位仓库根目录。
set -euo pipefail

cd "$(dirname "$0")/../../../.."

HEADER_DIR="crates/isle-abi/include"
SMOKE_SRC="crates/isle-abi/tools/c-smoke/main.c"
SO="target/debug/libisledesk.so"
BIN="target/c-smoke"

echo "==> cargo build -p isle-abi"
cargo build -p isle-abi

test -f "$SO" || { echo "未找到动态库 $SO"; exit 1; }

echo "==> 编译并链接 C smoke 程序"
cc -std=c99 -Wall -Wextra -Werror \
    -I "$HEADER_DIR" \
    "$SMOKE_SRC" \
    -L target/debug -lisledesk \
    -o "$BIN"

echo "==> 运行 smoke 程序"
LD_LIBRARY_PATH=target/debug ./"$BIN"

echo "==> 头文件语法检查（C89）"
echo '#include "isledesk.h"' | cc -x c -std=c89 -pedantic -fsyntax-only -I "$HEADER_DIR" -

echo "==> 头文件语法检查（C99）"
echo '#include "isledesk.h"' | cc -x c -std=c99 -Wall -Wextra -Werror -fsyntax-only -I "$HEADER_DIR" -

if command -v g++ >/dev/null 2>&1; then
    echo "==> 头文件语法检查（C++）"
    echo '#include "isledesk.h"' | g++ -x c++ -fsyntax-only -I "$HEADER_DIR" -
else
    echo "提示：未找到 g++，跳过 C++ 头文件检查"
fi

echo "==> 全部通过"
