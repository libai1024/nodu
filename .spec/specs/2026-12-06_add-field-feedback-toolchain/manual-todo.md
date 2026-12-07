# 需要用户授权或现场协助的验收

本机接有 ST-LINK/V2（usb:3-1.2.1）与用户的毕设实板。以下事项在获得授权前不执行。

## 实板只读验证（待授权）
- [ ] 不停机识别芯片并读取 RAM：确认 OpenOCD `init` 加 `read_memory` 期间目标持续运行（读 `uwTick` 两次，数值递增）。
- [ ] 用毕设工程副本的 ELF 按符号读取 `g_cs`、`g_scale`，与界面数值核对。
- [ ] 读取 OLED 显存 `g_fb` 并转成 PNG，与实屏核对。

## 需要写入实板的验证（待授权，会覆盖板内程序）
- [ ] 烧写带 `nodu_rtt` 的测试固件，验证 RTT 中文日志上行与指令下行；结束后恢复原固件与标定页。
- [ ] 带 `reserveTailKiB: 1` 的固件烧写后，核对 0x0800FC00 页内容未变。
- [ ] HSE 72 MHz 板卡包在带 8 MHz 晶振的板上启动；拔除或短接晶振验证 CSS 回退 HSI。

## 其他平台与发行
- [ ] Windows：在 Windows 构建机运行 `npm run build:native` 更新暂存侧车 `scope-extension/resources/bin/win32-x64/nodu-embedded.exe`（macOS 通用二进制已在本轮更新）。
- [ ] Windows：CLI 启动脚本、PATH 安装、钩子进程组结束、字体生成字节一致性。
- [ ] 发行安装包中 `resources/cli/` 与字体资源的装配检查。
