#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# 在 Windows (Git Bash / MSYS2) 上完成 Arduino IDE 1.8.19 + ESP32 3.3.12 便携版的最终清理、
# 异地路径迁移编译复验、开源声明生成与归档打包。
#
# 用法（在 libai 上执行）：
#   bash finalize-portable-win.sh [WORK_ROOT] [SKETCH_INO]
# 默认：
#   WORK_ROOT=/d/arduino-1.8.19-esp32-portable
#   SKETCH_INO='D:\arduino-1.8.19-esp32-portable\_test_sketch\esp32_firmware\esp32_firmware.ino'

set -euo pipefail

WORK_ROOT="${1:-/d/arduino-1.8.19-esp32-portable}"
SKETCH_INO="${2:-D:\\arduino-1.8.19-esp32-portable\\_test_sketch\\esp32_firmware\\esp32_firmware.ino}"
IDE_DIR="$WORK_ROOT/arduino-1.8.19"
PORTABLE_DIR="$IDE_DIR/portable"
OUT_DIR="$WORK_ROOT/dist"
ARCHIVE_NAME="Arduino-1.8.19-ESP32-3.3.12-Portable-win64"

echo "=== 1. 清理临时目录与非便携文件 ==="
rm -rf "$PORTABLE_DIR/tmp" "$PORTABLE_DIR/inventory.yaml"
find "$PORTABLE_DIR" -name "._*" -delete 2>/dev/null || true

echo "=== 2. 写入纯净无硬编码路径的 portable/preferences.txt ==="
cat > "$PORTABLE_DIR/preferences.txt" <<'EOF'
boardsmanager.additional.urls=https://espressif.github.io/arduino-esp32/package_esp32_index.json
board=esp32s3
target_package=esp32
target_platform=esp32
custom_USBMode=esp32s3_hwcdc
custom_CDCOnBoot=esp32s3_cdc
custom_UploadMode=esp32s3_default
editor.linenumbers=true
editor.code_folding=true
update.check=false
build.verbose=false
upload.verbose=true
EOF

echo "=== 3. 生成包内中文使用说明与开源协议声明 ==="
cat > "$IDE_DIR/README-使用说明.txt" <<'EOF'
Arduino for ESP32 - 离线便携版（Windows x64）
============================================================
版本：Arduino IDE 1.8.19 (原生 portable 模式) + Espressif ESP32 Core 3.3.12
整理：Nodu 开源生态 (https://nodu.top/arduino-esp32/)

一、快速上手（无需安装、无需联网）
1. 请将整个文件夹解压到不含中文和空格的路径，例如 D:\Arduino-ESP32\ 。
2. 双击本目录内的 arduino.exe 即可打开 Arduino IDE。
3. 所有开发板包位于 portable\packages\，所有 40 个常用库位于 portable\sketchbook\libraries\，
   完全不污染系统 C 盘目录（不会影响本机已安装的 Arduino IDE 2.x）。
4. ESP32-S3 原生 USB 烧录提示：
   工具 -> 开发板 -> esp32 -> ESP32S3 Dev Module
   工具 -> USB Mode -> Hardware CDC and JTAG
   工具 -> USB CDC On Boot -> Enabled

二、非官方整理与商标声明
本离线包包含未修改的官方 Arduino IDE 1.8.19 与 Espressif arduino-esp32 3.3.12，
并非 Arduino SA 或乐鑫官方发布的安装包。Arduino® 与 Espressif® 分别为各自权利人的注册商标。
完整开源许可证与上游源码获取方式请见同目录 THIRD-PARTY-LICENSES.txt。
EOF

cat > "$IDE_DIR/THIRD-PARTY-LICENSES.txt" <<'EOF'
Third-Party Open-Source Software Notices & Corresponding Source Links
=====================================================================

1. Arduino IDE 1.8.19
   License : GNU General Public License v2.0 (GPL-2.0)
   Source  : https://github.com/arduino/Arduino/releases/tag/1.8.19

2. Espressif arduino-esp32 Core 3.3.12
   License : GNU Lesser General Public License v2.1 (LGPL-2.1)
   Source  : https://github.com/espressif/arduino-esp32/releases/tag/3.3.12

3. Espressif Toolchains (esp-x32 / esp-rv32 GCC 2601, GDB 17.1, OpenOCD, esptool 5.3.1)
   License : GPL-2.0 / GPL-3.0 (with GCC Runtime Library Exception)
   Source  : https://github.com/espressif/crosstool-NG
             https://github.com/espressif/esptool
             https://github.com/espressif/openocd-esp32

4. Bundled Third-Party Arduino Libraries (40 libraries)
   Located in: portable/sketchbook/libraries/<LibraryName>/
   Each library retains its original LICENSE / COPYING and library.properties files.
EOF

echo "=== 4. 异地路径迁移编译复验（验证 40 库共存 + 零硬编码路径） ==="
RELOC_ROOT="$WORK_ROOT/_relocate_verify"
rm -rf "$RELOC_ROOT"
mkdir -p "$RELOC_ROOT"
mv "$IDE_DIR" "$RELOC_ROOT/Arduino-ESP32-Moved"
trap 'if [ -d "$RELOC_ROOT/Arduino-ESP32-Moved" ] && [ ! -d "$IDE_DIR" ]; then mv "$RELOC_ROOT/Arduino-ESP32-Moved" "$IDE_DIR"; fi' EXIT

"$RELOC_ROOT/Arduino-ESP32-Moved/arduino_debug.exe" \
  --board "esp32:esp32:esp32s3:USBMode=hwcdc,CDCOnBoot=cdc,UploadMode=default" \
  --verify \
  "$SKETCH_INO" 2>&1 | tee "$WORK_ROOT/_cache/verify-relocated-all40.log"

mv "$RELOC_ROOT/Arduino-ESP32-Moved" "$IDE_DIR"
rmdir "$RELOC_ROOT"

echo "=== 5. 校验无绝对路径残留并统计目录大小 ==="
if grep -rn "arduino-1.8.19-esp32-portable" "$PORTABLE_DIR/preferences.txt" >/dev/null 2>&1; then
  echo "ERROR: preferences.txt 中存在硬编码绝对路径！" >&2
  exit 1
fi
du -sh "$IDE_DIR" "$PORTABLE_DIR/packages" "$PORTABLE_DIR/sketchbook/libraries"

echo "=== 6. 归档打包与 SHA-256 生成 ==="
mkdir -p "$OUT_DIR"
if command -v 7z >/dev/null 2>&1; then
  rm -f "$OUT_DIR/$ARCHIVE_NAME.7z"*
  7z a -t7z -mx=7 -mmt=on "$OUT_DIR/$ARCHIVE_NAME.7z" "$IDE_DIR"
  sha256sum "$OUT_DIR/$ARCHIVE_NAME.7z" > "$OUT_DIR/$ARCHIVE_NAME.7z.sha256"
  ls -lh "$OUT_DIR/$ARCHIVE_NAME.7z" "$OUT_DIR/$ARCHIVE_NAME.7z.sha256"
else
  echo "未检测到 7z，改用 PowerShell Compress-Archive 生成 .zip（或先 choco install 7zip 后重跑可显著减小体积）"
  rm -f "$OUT_DIR/$ARCHIVE_NAME.zip"*
  powershell -NoProfile -Command "Compress-Archive -Path '$(cygpath -w "$IDE_DIR")' -DestinationPath '$(cygpath -w "$OUT_DIR/$ARCHIVE_NAME.zip")' -CompressionLevel Optimal"
  sha256sum "$OUT_DIR/$ARCHIVE_NAME.zip" > "$OUT_DIR/$ARCHIVE_NAME.zip.sha256"
  ls -lh "$OUT_DIR/$ARCHIVE_NAME.zip" "$OUT_DIR/$ARCHIVE_NAME.zip.sha256"
fi

echo "=== 全部完成！产物位于 $OUT_DIR ==="
