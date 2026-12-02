#include <Arduino.h>
#include <SPI.h>
#include <Adafruit_ILI9341.h>

// The two-pin constructor uses the hardware SPI host on the S3's default FSPI pins
// (SCK 12, MOSI 11), not software SPI.
constexpr int TFT_CS = 10;
constexpr int TFT_DC = 9;
Adafruit_ILI9341 tft(TFT_CS, TFT_DC);

void setup() {
  Serial.begin(115200);
  tft.begin(40000000);
  tft.fillScreen(ILI9341_NAVY);
  tft.fillRect(20, 20, 120, 80, ILI9341_RED);
  tft.fillCircle(160, 180, 50, ILI9341_GREEN);
  tft.setCursor(20, 270);
  tft.setTextColor(ILI9341_WHITE);
  tft.setTextSize(2);
  tft.print("hardware SPI");
  Serial.println("ILI9341:DRAWN");
}

void loop() { delay(1000); }
