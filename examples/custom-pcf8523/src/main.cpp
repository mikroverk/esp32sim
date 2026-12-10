#include <Arduino.h>
#include <Wire.h>
#include <RTClib.h>
RTC_PCF8523 rtc;
void setup() {
  Serial.begin(115200);
  Wire.begin(4, 5);
  if (!rtc.begin()) { Serial.println("RTC missing"); return; }
  if (rtc.lostPower()) rtc.adjust(DateTime(2026, 12, 5, 12, 0, 0));
  rtc.start();
}
void loop() {
  DateTime now = rtc.now();
  Serial.printf("RTC %04d-%02d-%02d %02d:%02d:%02d\n", now.year(), now.month(), now.day(), now.hour(), now.minute(), now.second());
  delay(1000);
}
