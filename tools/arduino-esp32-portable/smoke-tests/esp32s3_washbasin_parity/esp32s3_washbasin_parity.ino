/* SPDX-License-Identifier: MIT
 * Public ESP32-S3 smoke test exercising the exact header & library stack
 * (WiFi, Wire, Preferences, Adafruit_GFX, Adafruit_SSD1306, ArduinoMqttClient,
 * ArduinoJson, mbedtls HMAC/Base64, ESP-IDF GPIO/RTC headers + multi-file C/INO)
 * with zero private credentials or project secrets.
 */
#include <Arduino.h>
#include <Wire.h>
#include <WiFi.h>
#include <Preferences.h>
#include <Adafruit_GFX.h>
#include <Adafruit_SSD1306.h>
#include <ArduinoMqttClient.h>
#include <ArduinoJson.h>
#include <stdarg.h>
#include <math.h>
#include <time.h>
#include "soc/soc.h"
#include "soc/rtc_cntl_reg.h"
#include "driver/gpio.h"
#include "mbedtls/md.h"
#include "mbedtls/base64.h"

#include "helper_c.h"

static Adafruit_SSD1306 display(128, 64, &Wire, -1);
static WiFiClient wifiClient;
static MqttClient mqttClient(wifiClient);
static Preferences prefs;

void setup() {
  Serial.begin(115200);
  Wire.begin(8, 9);
  prefs.begin("smoke", false);
  display.begin(SSD1306_SWITCHCAPVCC, 0x3C);
  display.clearDisplay();
  display.setTextSize(1);
  display.setTextColor(SSD1306_WHITE);
  display.setCursor(0, 0);
  display.println(F("ESP32-S3 Portable OK"));
  display.display();

  JsonDocument doc;
  doc["chip"] = "esp32s3";
  doc["sum"] = helper_add_u32(410, 40);
  String payload;
  serializeJson(doc, payload);
  Serial.println(payload);

  unsigned char digest[32];
  const mbedtls_md_info_t *md = mbedtls_md_info_from_type(MBEDTLS_MD_SHA256);
  if (md) {
    mbedtls_md_hmac(md, (const unsigned char *)"demo-key", 8,
                    (const unsigned char *)payload.c_str(), payload.length(), digest);
  }
  unsigned char b64[64];
  size_t outLen = 0;
  mbedtls_base64_encode(b64, sizeof(b64), &outLen, digest, sizeof(digest));
  (void)outLen;

  WiFi.mode(WIFI_STA);
  mqttClient.setId("portable-smoke-test");
  gpio_set_direction(GPIO_NUM_2, GPIO_MODE_OUTPUT);
}

void loop() {
  mqttClient.poll();
  delay(100);
}
