// SPDX-License-Identifier: MIT
// Arduino for ESP32 - 离线版（nodu.top/arduino-esp32/）单点配置
// 上线站内压缩包直链或更新 SHA-256 时，仅修改本文件即可生效。

export const SITE_CONFIG = {
  bundleName: 'Arduino for ESP32 - 离线版',
  bundleVersion: '1.8.19-esp32-3.3.12',
  releaseDate: '2026-12-26',
  ideVersion: '1.8.19',
  esp32CoreVersion: '3.3.12',
  esp32BoardCount: 410,
  userLibraryCount: 40,
  noduHomeUrl: '../',
  repoUrl: 'https://github.com/libai1024/nodu',
  releasesUrl: 'https://github.com/libai1024/nodu/releases',
  issuesUrl: 'https://github.com/libai1024/nodu/issues',

  // 下载包配置：打包上传至 /srv/www/nodu.top/dl/arduino-esp32/ 后将 ready 设为 true 并填入精确体积与 SHA-256
  downloads: {
    windows: {
      ready: false,
      fileName: 'Arduino-1.8.19-ESP32-3.3.12-Portable-win64.7z',
      url: '/dl/arduino-esp32/Arduino-1.8.19-ESP32-3.3.12-Portable-win64.7z',
      sha256Url: '/dl/arduino-esp32/Arduino-1.8.19-ESP32-3.3.12-Portable-win64.7z.sha256',
      parts: [
        { label: '分卷 .001', url: '/dl/arduino-esp32/Arduino-1.8.19-ESP32-3.3.12-Portable-win64.7z.001' },
        { label: '分卷 .002', url: '/dl/arduino-esp32/Arduino-1.8.19-ESP32-3.3.12-Portable-win64.7z.002' },
        { label: '分卷 .003', url: '/dl/arduino-esp32/Arduino-1.8.19-ESP32-3.3.12-Portable-win64.7z.003' },
      ],
      sizeLabel: 'Windows 10 / 11 (x64) · 原生 portable 绿色版',
      sha256Preview: '待 Windows 封装脚本生成后写入 .sha256',
      pendingNote: '已完成 Windows 10 x64 便携目录部署、ESP32 3.3.12 全系工具链与 40 库装配及真实项目编译验收；待执行最终归档并上传至 nodu.top/dl/arduino-esp32/ 后即可直连下载。',
    },
  },

  // Windows 10 实测编译记录（基于真实项目 esp32_firmware / ESP32-S3）
  verification: {
    host: 'Windows 10 x64 (Build 19045)',
    compiler: 'arduino_debug.exe (Arduino IDE 1.8.19 原生 arduino-builder)',
    project: '基于 ESP32-S3 的移动式洗手台系统 (esp32_firmware.ino)',
    fqbn: 'esp32:esp32:esp32s3:USBMode=hwcdc,CDCOnBoot=cdc,UploadMode=default',
    flashBytes: 1054285,
    flashMaxBytes: 1310720,
    flashPct: 80,
    ramBytes: 48784,
    ramMaxBytes: 327680,
    ramPct: 14,
    mergedBinSize: '4 MB (0x400000 bytes)',
    esptoolVersion: '5.3.1',
  },
};

export const CHIP_FAMILIES = [
  {
    id: 'esp32s3',
    name: 'ESP32-S3',
    arch: 'Xtensa LX7 双核 · AI 向量指令 · 原生 USB',
    count: 161,
    featured: true,
    examples: ['ESP32S3 Dev Module', 'XIAO_ESP32S3', 'LOLIN S3', 'M5Stack CoreS3', 'Waveshare ESP32-S3'],
  },
  {
    id: 'esp32',
    name: 'ESP32',
    arch: 'Xtensa LX6 双核 · Wi-Fi + 经典蓝牙/BLE',
    count: 148,
    featured: true,
    examples: ['ESP32 Dev Module', 'AI Thinker ESP32-CAM', 'NodeMCU-32S', 'DOIT ESP32 DEVKIT V1', 'WEMOS LOLIN32'],
  },
  {
    id: 'esp32c3',
    name: 'ESP32-C3',
    arch: 'RISC-V 单核 · 高性价比物联网节点',
    count: 30,
    featured: false,
    examples: ['ESP32C3 Dev Module', 'XIAO_ESP32C3', 'LOLIN C3 Mini', 'AirM2M CORE ESP32C3'],
  },
  {
    id: 'esp32s2',
    name: 'ESP32-S2',
    arch: 'Xtensa LX7 单核 · 原生 USB OTG',
    count: 26,
    featured: false,
    examples: ['ESP32S2 Dev Module', 'LOLIN S2 Mini', 'Adafruit Feather ESP32-S2'],
  },
  {
    id: 'esp32c6',
    name: 'ESP32-C6',
    arch: 'RISC-V · Wi-Fi 6 + Zigbee + Thread',
    count: 21,
    featured: false,
    examples: ['ESP32C6 Dev Module', 'XIAO_ESP32C6', 'DFRobot Beetle ESP32-C6'],
  },
  {
    id: 'esp32c5',
    name: 'ESP32-C5',
    arch: 'RISC-V · 双频 2.4/5 GHz Wi-Fi 6',
    count: 10,
    featured: false,
    examples: ['ESP32C5 Dev Module', 'ESP32-C5-DevKitC-1'],
  },
  {
    id: 'esp32p4',
    name: 'ESP32-P4',
    arch: 'RISC-V 双核 400 MHz · 高性能多媒体 HMI',
    count: 7,
    featured: false,
    examples: ['ESP32P4 Dev Module', 'ESP32-P4 Function EV Board'],
  },
  {
    id: 'esp32h2',
    name: 'ESP32-H2 / C2 / C61',
    arch: 'RISC-V · 低功耗 BLE 5 / IEEE 802.15.4',
    count: 7,
    featured: false,
    examples: ['ESP32H2 Dev Module', 'ESP32C2 Dev Module', 'ESP32C61 Dev Module'],
  },
];

export const TOOLCHAIN_ITEMS = [
  { name: 'Arduino IDE 本体', version: '1.8.19', role: '原版未修改 Windows 解压版（内置 AVR 核心与 JRE）', license: 'GPL-2.0' },
  { name: 'esp32:esp32 核心包', version: '3.3.12', role: '乐鑫官方 Arduino-ESP32 核心、WiFi/BLE/FS 内置库与 410 板卡定义', license: 'LGPL-2.1' },
  { name: 'esp-x32 (Xtensa GCC)', version: '2601', role: 'ESP32 / ESP32-S2 / ESP32-S3 交叉编译器与标准库', license: 'GPL-3.0 + Runtime Exception' },
  { name: 'esp-rv32 (RISC-V GCC)', version: '2601', role: 'ESP32-C3 / C5 / C6 / H2 / P4 交叉编译器与标准库', license: 'GPL-3.0 + Runtime Exception' },
  { name: 'esptool_py', version: '5.3.1', role: '固件打包、合并 4 MB merged.bin 与串口烧录工具', license: 'GPL-2.0+' },
  { name: 'openocd-esp32', version: 'v0.12.0-esp32-20260424', role: 'JTAG / USB-JTAG 在线调试与烧录服务', license: 'GPL-2.0' },
  { name: 'xtensa / riscv32 GDB', version: '17.1_20260402', role: 'Xtensa 与 RISC-V 架构符号调试器', license: 'GPL-3.0' },
  { name: 'mklittlefs / mkspiffs / dfu-util', version: '4.0.2 / 0.2.3 / 0.11.0', role: '片上文件系统打包工具与 USB DFU 下载器', license: 'MIT / GPL-2.0' },
];

export const PORTABLE_TREE = [
  {
    id: 'root',
    label: 'arduino-1.8.19/',
    tag: '解压即用根目录',
    path: 'D:\\Arduino-ESP32-Portable\\arduino-1.8.19\\',
    summary: '整个离线环境收拢在一个文件夹内，放到任意不含中文和空格的盘符路径即可直接运行，不写注册表，不污染系统盘。',
    bullets: [
      '双击 arduino.exe 直接启动经典中文界面，无需管理员权限或安装向导',
      '支持直接拷进 U 盘或机房公共盘批量分发，换电脑不丢板卡和库',
      '自带原版 hardware/arduino/avr，兼顾 Arduino Uno / Nano / Mega 教学实验',
    ],
  },
  {
    id: 'packages',
    label: 'portable/packages/esp32/',
    tag: '410 款板卡 + 全套工具链',
    path: 'arduino-1.8.19/portable/packages/esp32/',
    summary: '存放完整的乐鑫官方 esp32:esp32 3.3.12 核心代码、全部 8 大芯片家族预编译 SDK（esp32s3-libs 等）及 Xtensa / RISC-V 交叉工具链。',
    bullets: [
      '编译阶段全部工具路径由 Arduino 1.8.19 自动按相对便携根目录动态解析',
      '完全隔离系统 %LOCALAPPDATA%\\Arduino15，不会和电脑上已装的 IDE 2.x 冲突',
      '包含 esptool 5.3.1、OpenOCD、mklittlefs、mkspiffs 与 dfu-util',
    ],
  },
  {
    id: 'libraries',
    label: 'portable/sketchbook/libraries/',
    tag: '40 个预装开源库',
    path: 'arduino-1.8.19/portable/sketchbook/libraries/',
    summary: '预装物联网、屏幕显示、温湿度/激光/称重/RFID 传感器、舵机与灯带等 40 个高频开源库，全部保留原版 library.properties 与 LICENSE。',
    bullets: [
      '打开任意 .ino 工程即可直接 #include，告别校园网或断网环境库管理器超时',
      '实测所有 40 个库共存下，洗手台 ESP32-S3 工程头文件解析精准无冲突',
      '用户后续自行放入该目录的新库同样自动跟随便携文件夹迁移',
    ],
  },
  {
    id: 'prefs',
    label: 'portable/preferences.txt',
    tag: '零硬编码路径预设',
    path: 'arduino-1.8.19/portable/preferences.txt',
    summary: '预置简洁便携配置：写入乐鑫官方附加开发板网址、开启行号与代码折叠、关闭离线启动升级弹窗，且绝不写入任何绝对盘符路径。',
    bullets: [
      'boardsmanager.additional.urls 已填好官方 package_esp32_index.json',
      '默认预选 ESP32S3 Dev Module（可随时在「工具 → 开发板」切换任意型号）',
      'update.check=false 避免无外网机房每次启动弹窗卡顿',
    ],
  },
];

// 全部 40 个已实装入 portable/sketchbook/libraries 的第三方库精确清单
export const LIBRARIES = [
  // 核心通信与物联网
  { name: 'ArduinoJson', version: '7.4.3', cat: 'iot', license: 'MIT', desc: '主流 JSON 解析与序列化库，物模型/API 通信必备', verified: true },
  { name: 'ArduinoMqttClient', version: '0.1.8', cat: 'iot', license: 'LGPL-2.1', desc: 'Arduino 官方 MQTT 客户端，适配 OneNET / EMQX 等平台', verified: true },
  { name: 'PubSubClient', version: '2.8', cat: 'iot', license: 'MIT', desc: '最经典的轻量级 MQTT 发布/订阅客户端库', verified: false },
  { name: 'WiFiManager', version: '2.0.17', cat: 'iot', license: 'MIT', desc: 'ESP32 网页 AP 配网门户，免硬编码 Wi-Fi 密码', verified: false },
  { name: 'WebSockets', version: '2.7.2', cat: 'iot', license: 'LGPL-2.1', desc: '实时全双工 WebSocket 客户端与服务端库', verified: false },
  { name: 'NTPClient', version: '3.2.1', cat: 'iot', license: 'MIT', desc: '轻量级 NTP 网络授时与时间戳同步库', verified: false },

  // 显示与界面
  { name: 'Adafruit SSD1306', version: '2.5.18', cat: 'display', license: 'BSD', desc: '0.96 寸 I2C/SPI 单色 OLED 屏幕驱动', verified: true },
  { name: 'Adafruit GFX Library', version: '2.0.1', cat: 'display', license: 'BSD', desc: 'Adafruit 通用图形绘制与字体核心库', verified: true },
  { name: 'Adafruit BusIO', version: '1.17.4', cat: 'display', license: 'MIT', desc: 'I2C / SPI 总线抽象底层依赖库', verified: true },
  { name: 'Adafruit SH110X', version: '2.1.15', cat: 'display', license: 'BSD', desc: '1.3 寸 SH1106 / SH1107 OLED 屏幕驱动', verified: false },
  { name: 'U8g2', version: '2.36.19', cat: 'display', license: 'BSD', desc: '全能单色 OLED / LCD 驱动库，内置海量中英文字库', verified: false },
  { name: 'TFT_eSPI', version: '2.5.43', cat: 'display', license: 'BSD', desc: 'ESP32 高速 SPI 彩屏驱动（ST7789 / ILI9341 / ST7735）', verified: false },
  { name: 'LiquidCrystal I2C', version: '1.1.2', cat: 'display', license: 'MIT', desc: 'I2C 转接板 LCD1602 / LCD2004 字符屏驱动', verified: false },
  { name: 'TM1637', version: '1.2.0', cat: 'display', license: 'LGPL-3.0', desc: '常见 4 位共阳数码管显示模块驱动', verified: false },

  // 环境与温湿度/气压/光照传感器
  { name: 'DHT sensor library', version: '1.4.7', cat: 'sensor', license: 'MIT', desc: 'DHT11 / DHT22 温湿度传感器驱动', verified: false },
  { name: 'Adafruit Unified Sensor', version: '1.2.0', cat: 'sensor', license: 'Apache-2.0', desc: 'Adafruit 系列传感器统一抽象依赖层', verified: false },
  { name: 'OneWire', version: '2.3.8', cat: 'sensor', license: 'MIT', desc: '单总线通信协议驱动（DS18B20 等前置依赖）', verified: false },
  { name: 'DallasTemperature', version: '4.0.6', cat: 'sensor', license: 'MIT', desc: 'DS18B20 防水数字温度传感器驱动', verified: false },
  { name: 'Adafruit AHTX0', version: '2.0.6', cat: 'sensor', license: 'BSD', desc: 'AHT10 / AHT20 高精度 I2C 温湿度传感器', verified: false },
  { name: 'Adafruit SHT31 Library', version: '2.2.2', cat: 'sensor', license: 'BSD', desc: 'SHT30 / SHT31 工业级温湿度传感器', verified: false },
  { name: 'Adafruit BME280 Library', version: '2.3.0', cat: 'sensor', license: 'BSD', desc: 'BME280 温湿度与大气压三合一传感器', verified: false },
  { name: 'Adafruit BMP280 Library', version: '3.0.0', cat: 'sensor', license: 'MIT', desc: 'BMP280 大气压与海拔估算传感器', verified: false },
  { name: 'BH1750', version: '1.3.0', cat: 'sensor', license: 'MIT', desc: 'BH1750 数字环境光照强度（Lux）传感器', verified: false },

  // 物理量测量、测距、称重、姿态、生物与定位
  { name: 'HX711 Arduino Library', version: '0.7.5', cat: 'measure', license: 'MIT', desc: 'HX711 24 位称重传感器 ADC 驱动', verified: false },
  { name: 'VL53L0X', version: '1.3.1', cat: 'measure', license: 'MIT', desc: 'Pololu 版 VL53L0X ToF 激光测距驱动', verified: false },
  { name: 'Adafruit_VL53L0X', version: '1.2.5', cat: 'measure', license: 'BSD', desc: 'Adafruit 版 VL53L0X 激光测距驱动', verified: false },
  { name: 'NewPing', version: '1.9.7', cat: 'measure', license: 'GPL-3.0', desc: 'HC-SR04 等超声波模块高精度测距与滤波库', verified: false },
  { name: 'Adafruit INA219', version: '1.2.3', cat: 'measure', license: 'BSD', desc: 'INA219 直流电流、电压与功率监测模块驱动', verified: false },
  { name: 'Adafruit MPU6050', version: '2.2.9', cat: 'measure', license: 'BSD', desc: 'MPU6050 六轴加速度计与陀螺仪姿态采集', verified: false },
  { name: 'MFRC522', version: '1.4.12', cat: 'measure', license: 'Unlicense', desc: 'RC522 13.56 MHz RFID/NFC 刷卡读卡模块', verified: false },
  { name: 'RTClib', version: '2.1.4', cat: 'measure', license: 'MIT', desc: 'DS3231 / DS1307 / PCF8523 硬件实时时钟芯片', verified: false },
  { name: 'SparkFun MAX3010x Pulse and Proximity Sensor Library', version: '1.1.2', cat: 'measure', license: 'MIT', desc: 'MAX30102 心率与血氧饱和度光学采集驱动', verified: false },
  { name: 'TinyGPSPlus', version: '1.0.3', cat: 'measure', license: 'LGPL-2.1', desc: 'ATGM336H / NEO-6M 等 NMEA GPS 定位数据解析', verified: false },

  // 执行器、灯带、输入与红外
  { name: 'ESP32Servo', version: '3.2.1', cat: 'actuator', license: 'LGPL-2.1', desc: 'ESP32 专用舵机与 PWM 控制库（兼容 Core 3.x）', verified: false },
  { name: 'Adafruit NeoPixel', version: '1.16.0', cat: 'actuator', license: 'LGPL-3.0', desc: 'WS2812 / SK6812 可寻址 RGB 灯带控制库', verified: false },
  { name: 'FastLED', version: '3.10.10', cat: 'actuator', license: 'MIT', desc: '高性能 RGB 灯带特效与色彩空间控制库', verified: false },
  { name: 'AccelStepper', version: '1.64', cat: 'actuator', license: 'GPL-2.0', desc: '步进电机加减速控制（支持 28BYJ-48 / A4988 / TMC）', verified: false },
  { name: 'OneButton', version: '2.6.2', cat: 'actuator', license: 'BSD', desc: '独立按键消抖、单击、双击与长按状态机', verified: false },
  { name: 'IRremote', version: '4.7.1', cat: 'actuator', license: 'MIT', desc: '红外遥控接收解码与发射控制库（NEC 等协议）', verified: false },
  { name: 'ESP32Encoder', version: '6.0.0', cat: 'actuator', license: 'BSD', desc: '基于 ESP32 硬件 PCNT 外设的旋转编码器计数库', verified: false },
];

export const LIB_CATEGORIES = [
  { id: 'all', label: '全部库' },
  { id: 'verified', label: '洗手台项目实测' },
  { id: 'iot', label: '物联网与通信' },
  { id: 'display', label: '屏幕与显示' },
  { id: 'sensor', label: '环境传感器' },
  { id: 'measure', label: '测距/称重/RFID/采集' },
  { id: 'actuator', label: '舵机/灯带/电机/输入' },
];
