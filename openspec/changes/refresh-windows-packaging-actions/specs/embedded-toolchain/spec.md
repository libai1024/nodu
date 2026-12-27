# Spec Delta

## ADDED Requirements

### Requirement: Windows 打包操作使用受支持的运行环境

桌面 Windows 流水线 SHALL 使用声明支持 Node.js 24 的已固定版本的 GitHub 官方操作，保持验证和交付所需的文件、版本与权限分离。

#### Scenario: 在验证分支执行两种安装验收

- **WHEN** 通过 GitHub 工作流验证 Windows 基础版和完整离线版
- **THEN** 检出、安装 Node 与上传报告的操作不依赖强制的旧运行时迁移。仅上传对应检查报告，不执行发布步骤

#### Scenario: 主分支准备发布

- **WHEN** 外部条件允许向既有草稿附加已验证的 Windows 产物
- **THEN** 下载操作只获取该次打包产生的指定文件集合，写权限仍限定在主分支对应的草稿步骤
