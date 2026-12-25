// SPDX-License-Identifier: MIT
// Nodu · 见微官网单点配置（nodu.top）
// 上线站内直链或备案号时，只需修改本文件，无需改动 HTML 结构。
export const SITE_CONFIG = {
  version: '2.0.0',
  domain: 'https://nodu.top',
  repoUrl: 'https://github.com/libai1024/nodu',
  releasesUrl: 'https://github.com/libai1024/nodu/releases',
  issuesUrl: 'https://github.com/libai1024/nodu/issues',
  docs: {
    home: 'https://github.com/libai1024/nodu/blob/main/docs/README.md',
    cli: 'https://github.com/libai1024/nodu/blob/main/docs/cli.md',
    noduJson: 'https://github.com/libai1024/nodu/blob/main/docs/nodu-json.md',
    keil: 'https://github.com/libai1024/nodu/blob/main/docs/keil-projects.md',
    workbench: 'https://github.com/libai1024/nodu/blob/main/docs/embedded-workbench.md',
    licenses: 'https://github.com/libai1024/nodu/blob/main/desktop/THIRD-PARTY-NOTICES.md',
  },
  updateFeedUrl: 'https://nodu.top/dl/nodu',
  downloads: {
    macos: {
      url: '/dl/nodu/installers/Nodu-2.0.0-stm32-mac-arm64.dmg',
      sha256Url: '/dl/nodu/installers/Nodu-2.0.0-stm32-mac-arm64.sha256',
      label: '直接下载 macOS 离线包 (.dmg)',
      direct: true,
    },
    windows: {
      url: '/dl/nodu/installers/Nodu-2.0.0-win32-x64-setup.exe',
      sha256Url: '/dl/nodu/installers/Nodu-2.0.0-win32-x64-setup.sha256',
      parts: [
        { label: '分卷 .001', url: '/dl/nodu/installers/Nodu-2.0.0-win32-x64.zip.001' },
        { label: '分卷 .002', url: '/dl/nodu/installers/Nodu-2.0.0-win32-x64.zip.002' },
        { label: '分卷 .003', url: '/dl/nodu/installers/Nodu-2.0.0-win32-x64.zip.003' },
      ],
      releaseUrl: 'https://github.com/libai1024/nodu/releases/tag/v2.0.0',
      label: '直接下载安装器 (.exe)',
      direct: true,
    },
  },
  // 备案号与公开联系邮箱：留空时不渲染对应页脚项，不在页面暴露占位文本
  icpNumber: '',
  icpUrl: 'https://beian.miit.gov.cn/',
  contactEmail: '',
};
