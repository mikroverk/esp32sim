#include <Arduino.h>
#include <Wire.h>
#include <SerLCD.h>
SerLCD lcd;
void setup() {
  Serial.begin(115200);
  Wire.begin(4, 5);
  lcd.begin(Wire);
  lcd.setBacklight(255, 0, 0);
  lcd.setContrast(5);
  lcd.clear();
  lcd.print("Hello, World!");
  Serial.println("SerLCD hello sent");
}
void loop() { delay(1000); }
