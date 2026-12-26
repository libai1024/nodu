// SPDX-License-Identifier: MIT
// Localized library descriptions. Installed versions come from the Windows build inventory.
export const LIBRARIES = [
  // 核心通信与物联网
  { name: 'ArduinoJson', cat: 'iot', desc: 'JSON 解析、序列化与 API 通信', verified: true },
  { name: 'ArduinoMqttClient', cat: 'iot', desc: 'Arduino 官方 MQTT 客户端，适配 OneNET / EMQX 等平台', verified: true },
  { name: 'PubSubClient', cat: 'iot', desc: '轻量级 MQTT 发布/订阅客户端库', verified: false },
  { name: 'WiFiManager', cat: 'iot', desc: 'ESP32 网页 AP 配网门户，免硬编码 Wi-Fi 密码', verified: false },
  { name: 'WebSockets', cat: 'iot', desc: '实时全双工 WebSocket 客户端与服务端库', verified: false },
  { name: 'NTPClient', cat: 'iot', desc: '轻量级 NTP 网络授时与时间戳同步库', verified: false },

  // 显示与界面
  { name: 'Adafruit SSD1306', cat: 'display', desc: 'I2C / SPI 单色 OLED 屏幕驱动', verified: true },
  { name: 'Adafruit GFX Library', cat: 'display', desc: 'Adafruit 通用图形绘制与字体核心库', verified: true },
  { name: 'Adafruit BusIO', cat: 'display', desc: 'I2C / SPI 总线抽象底层依赖库', verified: true },
  { name: 'Adafruit SH110X', cat: 'display', desc: '1.3 寸 SH1106 / SH1107 OLED 屏幕驱动', verified: false },
  { name: 'U8g2', cat: 'display', desc: '单色 OLED / LCD 驱动库，内置多种字体', verified: false },
  { name: 'TFT_eSPI', cat: 'display', desc: 'ESP32 高速 SPI 彩屏驱动（ST7789 / ILI9341 / ST7735）', verified: false },
  { name: 'LiquidCrystal I2C', cat: 'display', desc: 'I2C 转接板 LCD1602 / LCD2004 字符屏驱动', verified: false },
  { name: 'TM1637', cat: 'display', desc: '常见 4 位共阳数码管显示模块驱动', verified: false },

  // 环境与温湿度/气压/光照传感器
  { name: 'DHT sensor library', cat: 'sensor', desc: 'DHT11 / DHT22 温湿度传感器驱动', verified: false },
  { name: 'Adafruit Unified Sensor', cat: 'sensor', desc: 'Adafruit 系列传感器统一抽象依赖层', verified: false },
  { name: 'OneWire', cat: 'sensor', desc: '单总线通信协议驱动（DS18B20 等前置依赖）', verified: false },
  { name: 'DallasTemperature', cat: 'sensor', desc: 'DS18B20 数字温度传感器驱动', verified: false },
  { name: 'Adafruit AHTX0', cat: 'sensor', desc: 'AHT10 / AHT20 高精度 I2C 温湿度传感器', verified: false },
  { name: 'Adafruit SHT31 Library', cat: 'sensor', desc: 'SHT30 / SHT31 工业级温湿度传感器', verified: false },
  { name: 'Adafruit BME280 Library', cat: 'sensor', desc: 'BME280 温湿度与大气压三合一传感器', verified: false },
  { name: 'Adafruit BMP280 Library', cat: 'sensor', desc: 'BMP280 大气压与海拔估算传感器', verified: false },
  { name: 'BH1750', cat: 'sensor', desc: 'BH1750 数字环境光照强度（Lux）传感器', verified: false },

  // 物理量测量、测距、称重、姿态、生物与定位
  { name: 'HX711 Arduino Library', cat: 'measure', desc: 'HX711 24 位称重传感器 ADC 驱动', verified: false },
  { name: 'VL53L0X', cat: 'measure', desc: 'Pololu 版 VL53L0X ToF 激光测距驱动', verified: false },
  { name: 'Adafruit_VL53L0X', cat: 'measure', desc: 'Adafruit 版 VL53L0X 激光测距驱动', verified: false },
  { name: 'NewPing', cat: 'measure', desc: 'HC-SR04 等超声波模块高精度测距与滤波库', verified: false },
  { name: 'Adafruit INA219', cat: 'measure', desc: 'INA219 直流电流、电压与功率监测模块驱动', verified: false },
  { name: 'Adafruit MPU6050', cat: 'measure', desc: 'MPU6050 六轴加速度计与陀螺仪姿态采集', verified: false },
  { name: 'MFRC522', cat: 'measure', desc: 'RC522 13.56 MHz RFID/NFC 刷卡读卡模块', verified: false },
  { name: 'RTClib', cat: 'measure', desc: 'DS3231 / DS1307 / PCF8523 硬件实时时钟芯片', verified: false },
  { name: 'SparkFun MAX3010x Pulse and Proximity Sensor Library', cat: 'measure', desc: 'MAX30102 心率与血氧饱和度光学采集驱动', verified: false },
  { name: 'TinyGPSPlus', cat: 'measure', desc: 'ATGM336H / NEO-6M 等 NMEA GPS 定位数据解析', verified: false },

  // 执行器、灯带、输入与红外
  { name: 'ESP32Servo', cat: 'actuator', desc: 'ESP32 专用舵机与 PWM 控制库（兼容 Core 3.x）', verified: false },
  { name: 'Adafruit NeoPixel', cat: 'actuator', desc: 'WS2812 / SK6812 可寻址 RGB 灯带控制库', verified: false },
  { name: 'FastLED', cat: 'actuator', desc: '高性能 RGB 灯带特效与色彩空间控制库', verified: false },
  { name: 'AccelStepper', cat: 'actuator', desc: '步进电机加减速控制（支持 28BYJ-48 / A4988 / TMC）', verified: false },
  { name: 'OneButton', cat: 'actuator', desc: '独立按键消抖、单击、双击与长按状态机', verified: false },
  { name: 'IRremote', cat: 'actuator', desc: '红外遥控接收解码与发射控制库（NEC 等协议）', verified: false },
  { name: 'ESP32Encoder', cat: 'actuator', desc: '基于 ESP32 硬件 PCNT 外设的旋转编码器计数库', verified: false },
];

export const LIB_CATEGORIES = [
  { id: 'all', label: '全部库' },
  { id: 'verified', label: '项目实测' },
  { id: 'iot', label: '物联网与通信' },
  { id: 'display', label: '屏幕与显示' },
  { id: 'sensor', label: '环境传感器' },
  { id: 'measure', label: '测量与定位' },
  { id: 'actuator', label: '控制与输入' },
];

export const FILE_HELP = {
  ide: ['启动 Arduino IDE', '解压后直接双击运行。把整个文件夹复制到另一台 Windows 电脑，就能带走板卡、库和设置。'],
  boards: ['乐鑫板卡与工具链', '包含 ESP32 Core 3.3.12、各平台 SDK、Xtensa 与 RISC-V 编译器以及烧录工具。无需在开发板管理器里重复下载。'],
  libraries: ['预装库和自己的库', '把新增的库放在这里，再重新启动 IDE。每个库应有独立目录，通常能在里面找到 library.properties。'],
  preferences: ['便携版偏好设置', '保存开发板选项、附加开发板网址和编辑器偏好。默认选择 ESP32S3 Dev Module，可以在「工具」菜单里切换。'],
};
