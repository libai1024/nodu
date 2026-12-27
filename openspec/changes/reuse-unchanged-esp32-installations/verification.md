# 相同 ESP32 工具的复用验收

把“接收新 ZIP”与“使用已有工具”分开处理。每次选择、下载新文件，仍核对当前版本钉住的名称、大小及整包 SHA-256。已有工具按平台、归档内容和编辑工具清单查找，逐项核实收据和可用性。工具改变时需要匹配的新包。缺少新标识的早期清单保留按 ZIP 摘要查找的方式，不批量迁移或删除用户的旧目录。

- [原情况](before.json) 中，仅改变发布版本和归档位置就可能产生不同的整包摘要。
- [Mac 验收](macos-arm64-reuse.json) 使用两个真实的 ZIP。版本分别为 2.1.0 和本地测试的 2.1.10，大小分别为 753,541,050 和 753,541,051 字节。应用版本仅在测试进程中切换。断网且禁止写入安装和资源目录时，已有的 886,830,709 字节工具继续使用，安装目录只有一份，收据未变，编辑工具核验通过。尝试把旧 ZIP 当作新包导入会被拒绝。
- [Windows](../isolate-base-update-feed/windows-x64-base.json) 在本地导入、受控流式下载两条路径都验证单目录复用。Windows 跨版本情况使用重打包元数据模拟。[同版重新生成](../isolate-base-update-feed/windows-x64-rebuild.json) 单独对比了两份完整 ZIP 及语言工具入口的 SHA-256。
- [基础版](../isolate-base-update-feed/macos-arm64-offline.json) 和 [完整离线版](../isolate-base-update-feed/macos-arm64-offline-full.json) 都在禁网情况下完成 C3、S3 两种准备顺序、语言服务、缺失编译器恢复、清理和再编译。[传输验收](../isolate-base-update-feed/macos-arm64-download.json) 覆盖主动取消和再试。

两种安装目录互不混合。上述结果适用于工具内容一致且已有收据完整的安装。完整应用、历史 CLI 缓存、便携目录或手动另存的 ZIP 不会被自动清理。
