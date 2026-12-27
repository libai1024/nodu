# Tasks

## 1. 版本和源码

负责 VERSION、desktop/package.json、desktop/package-lock.json、desktop/{browser-app,electron-app,scope-extension}/package.json、.github/workflows/nodu-windows.yml 与本变更目录。执行 `git diff --check`、`node --test scripts/windows-draft.test.cjs`、`openspec validate --all --strict`。

- [x] 1.1 同步版本并与上轮验收源码比较，检查新版本、工作流和草稿规则。

## 2. 分平台构建与验收

负责干净的发布源码副本、GitHub Actions 和草稿附件。执行 `gh workflow run nodu-windows.yml --ref main -f version=2.1.1 -f delivery=full-and-base`、`npm run package:electron -- --arch arm64 --profile base`、`npm run package:electron -- --arch arm64 --profile full`、`shasum -a 256 -c`。执行 Rust workspace 的 fmt、clippy、doc、`cargo test --locked --workspace --features nodu-embedded/test-doubles,nodu-device/mock`、`node --test scope-extension/test/*.cjs scripts/*.test.cjs`、`npm run check:licenses` 与 `npm run check:brand`。

- [ ] 2.1 从同一提交构建两端基础版和完整离线版，复验工具链、离线导入、编译和可选资源。
- [ ] 2.2 逐项核对草稿附件、索引、源码和 SHA-256，确认无缺失或同名旧包。

## 3. 发布与公开下载

负责 GitHub Release、docs/releases/2.1.1.md 和本变更的验收记录。执行 `gh release view v2.1.1`、实际附件下载校验、`openspec validate --all --strict`。

- [ ] 3.1 公开发行并核对版本标签、公开下载和基础版配套 ZIP，记录结果和测试范围。
