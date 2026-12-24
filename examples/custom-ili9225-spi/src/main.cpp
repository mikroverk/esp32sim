#include <Arduino.h>
#include <SPI.h>
#include <TFT_22_ILI9225.h>

// The hardware-SPI constructor (no SDI/CLK pins) uses the S3's default FSPI pins (SCK 12,
// MOSI 11); RS and CS are GPIOs the library drives with digitalWrite.
constexpr int TFT_RST = 8;
constexpr int TFT_RS = 9;
constexpr int TFT_CS = 10;
TFT_22_ILI9225 tft(TFT_RST, TFT_RS, TFT_CS, -1);

void setup() {
  Serial.begin(115200);
  tft.begin();
  tft.fillRectangle(10, 20, 89, 79, COLOR_RED);
  tft.drawCircle(120, 150, 40, COLOR_GREEN);
  tft.drawLine(0, 219, 175, 0, COLOR_YELLOW);
  tft.setFont(Terminal6x8);
  tft.drawText(10, 200, "hardware SPI", COLOR_WHITE);
  Serial.println("ILI9225:DRAWN");
}

void loop() { delay(1000); }
