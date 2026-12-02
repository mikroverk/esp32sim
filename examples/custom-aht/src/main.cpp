#include <Arduino.h>
#include <Wire.h>
#include <Adafruit_AHTX0.h>

Adafruit_AHTX0 sensor;

void setup() {
  Serial.begin(115200);
  Wire.begin(8, 9);
  if (!sensor.begin(&Wire)) {
    Serial.println("AHT init failed");
    return;
  }
  sensors_event_t humidity, temperature;
  if (!sensor.getEvent(&humidity, &temperature)) {
    Serial.println("AHT read failed");
    return;
  }
  Serial.printf("AHT temperature %.2f C humidity %.2f %%\n", temperature.temperature, humidity.relative_humidity);
}
void loop() { delay(1000); }
