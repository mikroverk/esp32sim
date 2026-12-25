#include <Arduino.h>
#include <Arduino_GFX_Library.h>
#include <Arduino_GC9B72.h>

// Arduino_ESP32SPI drives the S3's FSPI host on SCK 12 and MOSI 11; D/C and CS are GPIOs.
constexpr int TFT_SCLK = 12;
constexpr int TFT_MOSI = 11;
constexpr int TFT_CS = 10;
constexpr int TFT_DC = 9;
constexpr int TFT_RST = 8;
Arduino_DataBus *bus = new Arduino_ESP32SPI(TFT_DC, TFT_CS, TFT_SCLK, TFT_MOSI, GFX_NOT_DEFINED);
Arduino_GFX *gfx = new Arduino_GC9B72(bus, TFT_RST, 0, false, 360, 360);

void setup() {
  Serial.begin(115200);
  gfx->begin(20000000);
  gfx->fillScreen(BLUE);
  gfx->fillRect(120, 120, 120, 120, WHITE);
  gfx->fillRect(10, 10, 50, 50, RED);
  gfx->fillCircle(180, 300, 40, GREEN);
  gfx->setCursor(110, 60);
  gfx->setTextColor(WHITE);
  gfx->setTextSize(3);
  gfx->print("GC9B72");
  Serial.println("GC9B72:DRAWN");
}

void loop() { delay(1000); }
