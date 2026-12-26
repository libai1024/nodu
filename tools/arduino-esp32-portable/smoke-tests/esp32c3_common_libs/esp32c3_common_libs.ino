/* SPDX-License-Identifier: MIT
 * Public ESP32-C3 (RISC-V) smoke test verifying the RISC-V toolchain + common
 * sensor/actuator/MQTT libraries coexist cleanly in portable/sketchbook/libraries.
 */
#include <Arduino.h>
#include <WiFi.h>
#include <PubSubClient.h>
#include <ArduinoJson.h>
#include <ESP32Servo.h>
#include <DHT.h>
#include <OneWire.h>
#include <DallasTemperature.h>
#include <Adafruit_NeoPixel.h>
#include <OneButton.h>

static WiFiClient netClient;
static PubSubClient mqtt(netClient);
static Servo servo;
static DHT dht(4, DHT22);
static OneWire oneWire(5);
static DallasTemperature sensors(&oneWire);
static Adafruit_NeoPixel strip(1, 8, NEO_GRB + NEO_KHZ800);
static OneButton button(9, true);

void setup() {
  Serial.begin(115200);
  dht.begin();
  sensors.begin();
  servo.attach(6);
  strip.begin();
  strip.show();
  mqtt.setClient(netClient);
  button.attachClick([]() { Serial.println(F("click")); });

  JsonDocument doc;
  doc["chip"] = "esp32c3";
  doc["temp"] = dht.readTemperature();
  String out;
  serializeJson(doc, out);
  Serial.println(out);
}

void loop() {
  button.tick();
  delay(50);
}
