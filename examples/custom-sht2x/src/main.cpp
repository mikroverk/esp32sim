#include <Arduino.h>
#include <Wire.h>
#ifdef SI7021
#include <Adafruit_Si7021.h>
Adafruit_Si7021 sensor(&Wire);
#else
#include <Adafruit_HTU21DF.h>
Adafruit_HTU21DF sensor;
#endif

void setup() {
  Serial.begin(115200);
  Wire.begin(4, 5);
#ifdef SI7021
  if (!sensor.begin()) { Serial.println("BEGIN FAIL"); return; }
  Serial.printf("MODEL:%d REV:%d\n", sensor.getModel(), sensor.getRevision());
  Serial.printf("RH:%.4f T:%.4f\n", sensor.readHumidity(), sensor.readTemperature());
#else
  if (!sensor.begin(&Wire)) { Serial.println("BEGIN FAIL"); return; }
  Serial.printf("T:%.4f RH:%.4f\n", sensor.readTemperature(), sensor.readHumidity());
#endif
}
void loop() { delay(1000); }
