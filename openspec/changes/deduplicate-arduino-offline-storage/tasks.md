# Tasks

## 1. 受管归档与就绪证据

范围为 `desktop/scope-extension/src/node/nodu-arduino-{offline,environment-cache}.ts` 与同名测试。先执行 `npm --prefix desktop/scope-extension run compile`。

- [x] 1.1 区分工具与默认引导就绪，核对编译器别名、内置工具与旧记录失效。运行 `node --test desktop/scope-extension/test/arduino-environment-cache.cjs`。
- [x] 1.2 分离可回收归档和常驻文件，验证迁移、摘要、链接、取消、重入与非受管文件保护。运行 `node --test desktop/scope-extension/test/arduino-offline.cjs`。

## 2. 服务接入与导出兼容

范围为 `desktop/scope-extension/src/node/nodu-arduino-{server,toolchain,simulation-package}.ts`、对应测试及 `desktop/scripts/arduino-release.md`。执行 `npm --prefix desktop/scope-extension run compile`。

- [x] 2.1 打开、准备及直接编译采用同一归档策略，仿真使用稳定来源，保留 CLI 离线恢复。补充服务测试及说明，用 `node --test desktop/scope-extension/test/arduino-{storage,offline,toolchain,build}.cjs` 验证成功、失败和归档缺失路径。

## 3. 离线实测

范围为 `desktop/scripts/arduino-offline.e2e.cjs`、`desktop/scripts/windows-installed-smoke.cjs`、共用的 `desktop/scripts/arduino-archive-check.cjs`、验收记录与本变更任务状态。

- [x] 3.1 为双芯片验收加入体积检查，运行 `node desktop/scripts/arduino-offline.e2e.cjs --bundles desktop/.tools/arduino-release` 和 `node --check desktop/scripts/windows-installed-smoke.cjs`。记录真实测试与 Windows 发布清单的不同口径，运行 `openspec validate --all --strict` 和项目 Rust 门禁。
