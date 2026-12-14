# CI 集成建议（QA 脚本静态自检）

> 本文件**只给建议补丁片段**，不修改 `.github/workflows/ci.yml`。是否合入、何时合入由组长/维护者决定。
> 纪律：本次提交不新增根 `Cargo.toml`、不改 `.github/`；现有 CI 在检测到根 `Cargo.toml` 前跳过 cargo fmt/clippy/test，因此本次 QA 提交不会让 CI 变红。

## 1. 现状

当前 `.github/workflows/ci.yml`（`windows-latest`）：

- `detect` 步骤：根目录存在 `Cargo.toml` 才启用 Rust 工具链与缓存；
- 存在时依次跑 `cargo fmt --check` → `cargo clippy -- -D warnings` → `cargo test --workspace --all-targets`；
- 根 `Cargo.toml` 尚未入库，cargo 门禁实际跳过。

QA 工具集（`tools/qa/`）的 CI 可运行部分是 `ci-run.ps1`：纯 AST 语法解析、`lib.psm1` 纯函数自测，不依赖真机、不依赖 `isled.exe`、不调用 Win32，可在 Linux/macOS runner 上跑；但现有 workflow 只绑定 `windows-latest` 且无 PowerShell 自检步骤。

## 2. 建议补丁（追加到现有 workflow）

### 2.1 目标

- 对 `tools/qa/` 下全部 `.ps1` / `.psm1` 做 AST 语法解析门禁；
- 跑 `lib.psm1` 纯函数自测（DIP 换算、矩形容差、报告往返）；
- PSScriptAnalyzer 模块不可用时跳过，不计失败（与 `ci-run.ps1` 的 SKIP 口径一致）。

### 2.2 建议 YAML 片段

> 与现有 workflow 同一 `jobs:` 下新增一个独立 job；不改动既有 `check` job 的条件分支。

```yaml
  qa-powershell:
    name: QA PowerShell 静态自检
    runs-on: ubuntu-latest   # ci-run.ps1 不调用 Win32，可在 Linux runner 跑
    steps:
      - uses: actions/checkout@v4

      - name: 安装 PowerShell
        uses: pwsh-action/setup-pwsh@v3
        with:
          pwsh-version: 7.4

      - name: QA 脚本解析与自测
        shell: pwsh
        run: pwsh -NoProfile -File ./tools/qa/ci-run.ps1

      - name: 上传自检报告
        if: always()
        uses: actions/upload-artifact@v4
        with:
          name: qa-ci-report
          path: tools/qa/evidence/ci-run-selfcheck.json
          if-no-files-found: ignore
```

### 2.3 备选：保留 Windows runner

若希望与现有 `windows-latest` 环境对齐，可把 `runs-on` 改为 `windows-latest`，并去掉 `setup-pwsh`（Windows 自带 PowerShell 5.1），步骤改为：

```yaml
      - name: QA 脚本解析与自测
        shell: powershell
        run: powershell -NoProfile -File .\tools\qa\ci-run.ps1
```

## 3. 为什么这么加

| 设计点 | 理由 |
| --- | --- |
| 独立 job，不动既有 `check` job | 现有 cargo 门禁受 `Cargo.toml` 存在性控制；QA 静态检查与 Rust 编译互不阻塞，避免互相拖红 |
| 先跑 AST 解析 + 纯函数自测 | 这两类不依赖真机/内核，能在 CI 闭环拦截语法错误与换算/比对回归；窗口与交互类断言已在 `verify-surfaces.ps1` 标 SKIP，不进 CI 门禁 |
| `ci-run.ps1` 退出码即门禁 | 解析错误 / 自测失败退出 1，job 红；Analyzer 缺失走 SKIP 退出 0，不误伤 |
| 报告作为 artifact 上传 | 失败时可回溯汇总计数与实测值；`if-no-files-found: ignore` 避免空产物导致 job 红 |
| 不引入根 `Cargo.toml` | 保持现有 detect 分支行为；Rust 测试门禁随 workspace 落地后再开 |

## 4. 失败会怎样

| 情形 | job 表现 | 处置 |
| --- | --- | --- |
| `.ps1` / `.psm1` 存在 AST 解析错误 | `ci-run.ps1` 退出 1，`CI-PARSE = FAIL`，job 红 | 按报告 `File / Line / Message` 修复语法 |
| DIP 换算 / 矩形比对 / 报告往返自测失败 | 对应 `CI-DIP / CI-RECT / CI-REPORT = FAIL`，退出 1，job 红 | 核对 §2.3 换算口径与 `lib.psm1` 实现 |
| PSScriptAnalyzer 未安装 | `CI-ANALYZER = SKIP`，退出 0，job 绿 | 后续可在 workflow 加装 PSGallery 模块（见 §5），不阻断当前门禁 |
| 脚本依赖的 Win32 采集不可用 | 相关探测在脚本内已 SKIP；`ci-run.ps1` 不触达这些路径 | 无需 CI 处置 |

## 5. 后续可叠加项（非本次范围）

- **PSScriptAnalyzer 安装**：在 job 内 `Install-Module PSScriptAnalyzer -Scope CurrentUser`，启用规则级门禁；模块安装耗时与镜像可用性需评估。
- **Rust 测试门禁**：根 `Cargo.toml` / workspace 入库后，既有 `check` job 的 `cargo test` 会自动生效；L1 单元用例映射见 `tests/README.md`。
- **真机/窗口站验收**：`crash-inject.ps1`、`verify-surfaces.ps1` 依赖 Windows 桌面会话与 `isled.exe`，不进 CI；纳入里程碑真机手测（见 `docs/qa/test-plan.md` L2/L3）。
- **证据归档**：长稳（8h soak）、崩溃回放、帧分段耗时等报告体量较大，建议产物单独留存，不进 CI artifact。

## 6. 合入检查清单

- [ ] 新增 job 不修改既有 `check` job 与 detect 分支；
- [ ] 未新增根 `Cargo.toml`、未改 `crates/`、`bins/`、`apps/`、`design/`；
- [ ] `ci-run.ps1` 在不带 `isled.exe` 的环境退出码为 0（SKIP 不计失败）；
- [ ] 失败时报告 artifact 可下载核对。
