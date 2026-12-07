#include <Arduino.h>
#include <Wire.h>

void setup() {
  Serial.begin(115200);
  Wire.begin(4, 5);
  Wire.beginTransmission(0x5f);
  Serial.printf("KB:FOUND:%d\n", Wire.endTransmission() == 0);
  Wire.beginTransmission(0x5f);
  Wire.write(0xf1);
  Wire.endTransmission();
  Wire.requestFrom(0x5f, 1);
  Serial.printf("KB:VERSION:%d\n", Wire.available() ? Wire.read() : -1);
  Serial.println("KB:READY");
}
void loop() {
  Wire.requestFrom(0x5f, 1);
  if (Wire.available()) { int key = Wire.read(); if (key) Serial.printf("KB:%02X\n", key); }
  delay(50);
}
