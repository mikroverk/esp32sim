#include <Arduino.h>
#include <Wire.h>
#include <Adafruit_MCP23X17.h>
#include <PCF8574.h>

Adafruit_MCP23X17 mcp;
PCF8574 pcf(0x38);

void setup() {
  Serial.begin(115200);
  Wire.begin(4, 5);
  if (!mcp.begin_I2C(0x20, &Wire) || !pcf.begin()) {
    Serial.println("BEGIN FAIL"); return;
  }
  mcp.pinMode(0, OUTPUT);
  mcp.pinMode(3, INPUT);
  pcf.write(2, HIGH);
}
void loop() {
  mcp.digitalWrite(0, HIGH);
  pcf.write(7, LOW);
  Serial.printf("MCP:%d PCF:%d\n", mcp.digitalRead(3), pcf.read(2));
  delay(500);
  mcp.digitalWrite(0, LOW);
  pcf.write(7, HIGH);
  delay(500);
}
