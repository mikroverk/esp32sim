#include <Arduino.h>
#include <Wire.h>
#include <Adafruit_DRV2605.h>

Adafruit_DRV2605 drv;
void setup() {
  Serial.begin(115200);
  Wire.begin(4, 5);
  if (!drv.begin()) { Serial.println("DRV2605L not found"); return; }
  drv.selectLibrary(1);
  drv.setMode(DRV2605_MODE_INTTRIG);
  drv.setWaveform(0, 1);
  drv.setWaveform(1, 0);
  drv.go();
  Serial.println("DRV2605L effect 1 started");
}
void loop() { delay(1000); }
