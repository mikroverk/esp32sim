#include <Arduino.h>
#include <Wire.h>
#include <Adafruit_BMP3XX.h>

Adafruit_BMP3XX bmp;
void setup() {
  Serial.begin(115200);
  Wire.begin(4, 5);
  if (!bmp.begin_I2C(0x77, &Wire)) { Serial.println("BMP:BEGIN:FAIL"); return; }
  Serial.printf("BMP:CHIP:%02x\n", bmp.chipID());
  if (!bmp.performReading()) { Serial.println("BMP:READ:FAIL"); return; }
  Serial.printf("BMP:READ:%.3f:%.2f\n", bmp.temperature, bmp.pressure);
}
void loop() { delay(1000); }
