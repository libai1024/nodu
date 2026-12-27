# Design

## Context

已验证 Windows x64 和 Apple Silicon 的安装内容及构建历史行为。旧版没有配套可选包，主机间的可选包也不能互换。需要独立版本号和按提交核验的草稿。

## Goals / Non-Goals

- 两端使用同一提交和语义版本，基础版为默认推荐。完整离线版可独立使用。
- 不改 Rust 所有权、设备操作接口、网站部署和增量更新服务。不对用户目录进行迁移或写入。

## Decisions

- 发布变更限于 VERSION、desktop 根目录及三个工作区的包元数据和锁文件、.github/workflows/nodu-windows.yml、docs/releases/2.1.1.md 及本变更目录。合入已验收的桌面和工具改动。保留工作区其他待提交内容。
- GitHub Actions 使用 main 上的 full-and-base。仅允许成功验收的作业向相同提交的草稿添加 Windows 文件。Mac 在干净的独立目录构建。发布前比较资产列表、字节数、SHA-256、主机和版本。发布后从公开地址复验。
- 沿用此前 swe-2-1-max 审阅关于构建输入一致性、路径边界与设备写入隔离的结论。无新增 Rust 接口或语言迁移。保留 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 与 rust-port 规则。

## Risks / Trade-offs

- 传输失败时保留草稿，按已存在的资产逐个复查，补传缺失文件。不得覆盖历史发布。
- 公开前无法用匿名下载验证草稿。公开后再用实际应用的下载路径校验。验证过程使用隔离工作目录，禁止实板访问。
