#include <Arduino.h>
#include <SPI.h>
#include <Adafruit_SSD1351.h>

// SCLK 12, MOSI 11 (the S3's default FSPI pins), CS 10, D/C 9.
#ifdef SOFTWARE_SPI
Adafruit_SSD1351 oled(128, 128, 10, 9, 11, 12);
#else
Adafruit_SSD1351 oled(128, 128, &SPI, 10, 9);
#endif

#ifndef ROTATION
#define ROTATION 0
#endif

void setup() {
  Serial.begin(115200);
  oled.begin();
  oled.setRotation(ROTATION);
  oled.fillScreen(0x0000);
  oled.fillRect(0, 0, 40, 20, 0xF800);    // red, top left
  oled.fillRect(100, 0, 28, 30, 0x07E0);  // green, top right
  oled.fillRect(0, 98, 60, 30, 0x001F);   // blue, bottom left
  oled.setTextSize(2);
  oled.setCursor(20, 50);
  oled.print("SSD1351");
  Serial.println("SSD1351:DRAWN");
}

void loop() { delay(1000); }
