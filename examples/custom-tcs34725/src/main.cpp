#include <Arduino.h>
#include <Wire.h>
#include <Adafruit_TCS34725.h>
Adafruit_TCS34725 sensor(TCS34725_INTEGRATIONTIME_2_4MS, TCS34725_GAIN_1X);
void setup() {
  Serial.begin(115200);
  Wire.begin(4, 5);
  if (!sensor.begin()) { Serial.println("TCS:BEGIN:FAIL"); return; }
  uint16_t r, g, b, c;
  sensor.getRawData(&r, &g, &b, &c);
  Serial.printf("TCS:RAW:%u:%u:%u:%u\n", r, g, b, c);
  sensor.setIntegrationTime(TCS34725_INTEGRATIONTIME_24MS);
  sensor.setGain(TCS34725_GAIN_4X);
  sensor.getRawData(&r, &g, &b, &c);
  Serial.printf("TCS:SCALED:%u:%u:%u:%u\n", r, g, b, c);
}
void loop() { delay(1000); }
