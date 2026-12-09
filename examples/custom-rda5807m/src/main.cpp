#include <Arduino.h>
#include <Wire.h>
#include <RDA5807.h>

RDA5807 radio;
void setup() {
  Serial.begin(115200);
  Wire.begin(4, 5);
  radio.setup();
  radio.setFrequency(9470);
  Serial.printf("Frequency=%u RSSI=%u\n", radio.getRealFrequency(), radio.getRssi());
}
void loop() { delay(1000); }
