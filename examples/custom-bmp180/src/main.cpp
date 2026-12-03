#include <Arduino.h>
#include <Wire.h>
#include <Adafruit_BMP085.h>

Adafruit_BMP085 bmp;
void setup() {
  Serial.begin(115200);
  Wire.begin(8, 9);
  if (!bmp.begin()) { Serial.println("BMP180 not found"); return; }
  Serial.printf("Temperature %.1f C\n", bmp.readTemperature());
  Serial.printf("Pressure %ld Pa\n", (long)bmp.readPressure());
}
void loop() { delay(1000); }
