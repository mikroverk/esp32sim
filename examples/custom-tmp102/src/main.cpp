#include <Arduino.h>
#include <Wire.h>
#ifdef TMP102_EXAMPLE
#include <SparkFunTMP102.h>
TMP102 sensor;
#else
#include <Protocentral_MAX30205.h>
MAX30205 sensor;
#endif

void setup() {
  Serial.begin(115200);
  Wire.begin(4, 5);
#ifdef TMP102_EXAMPLE
  if (!sensor.begin(0x48, Wire)) { Serial.println("TMP:BEGIN:FAIL"); return; }
  Serial.printf("TMP:C:%.4f\n", sensor.readTempC());
  sensor.setExtendedMode(1);
  Serial.printf("TMP:EM:%.4f\n", sensor.readTempC());
  sensor.setLowTempC(20);
  sensor.setHighTempC(30);
  Serial.printf("TMP:LIMITS:%.4f:%.4f\n", sensor.readLowTempC(), sensor.readHighTempC());
#else
  if (!sensor.scanAvailableSensors() || !sensor.begin()) { Serial.println("MAX:BEGIN:FAIL"); return; }
  Serial.printf("MAX:C:%.5f\n", sensor.getTemperature());
  Serial.printf("MAX:F:%.4f\n", sensor.getTemperatureF());
#endif
}
void loop() { delay(1000); }
