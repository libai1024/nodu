# Tasks

## 1. 打包与复用

负责 desktop/scripts/esp32-pack.py、esp32-pack.test.py 及 desktop/scope-extension 下的 src/node/nodu-arduino-pack.ts、nodu-arduino-storage.ts 和 test/arduino-storage.cjs。执行 `python3 -I desktop/scripts/esp32-pack.test.py`、在 desktop 编译扩展并运行 `node --test scope-extension/test/arduino-{storage,download,offline}.cjs` 以及 `openspec validate --all --strict`。

- [x] 1.1 两个版本相同的工具共用一套安装，拒绝有变动或错配的工具、损坏的描述与错误的新来件，旧描述保持兼容。

## 2. 验收与说明

负责 desktop/scripts 的 k210-offline-smoke.cjs、arduino-offline.e2e.cjs、arduino-language.e2e.cjs、windows-installed-smoke.cjs、windows-installed-smoke.ps1、packaged-arduino-acceptance-loader.cjs 和 arduino-release.md，以及本变更验收记录。运行 `node --test desktop/scripts/*pack*.test.cjs`、两种 Mac 成品、GitHub Windows `verify-only` 和 `openspec validate --all --strict`。

- [x] 2.1 在成品上验证新标识、单份存储、下载与本地导入、离线编译和语言服务。记录旧版未使用新标识的兼容边界。
