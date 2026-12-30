#include <Arduino.h>
#include <GxEPD2_BW.h>
#include <Fonts/FreeMonoBold9pt7b.h>

// A 4.26" GDEQ0426T82 (SSD1677) on SPI2's default FSPI pins SCK 12 and MOSI 11, with CS 10, D/C 9,
// RST 8 and BUSY 7. A full refresh, a partial one, then deep sleep.
using Panel = GxEPD2_426_GDEQ0426T82;
GxEPD2_BW<Panel, Panel::HEIGHT / 4> epd(Panel(/* cs */ 10, /* dc */ 9, /* rst */ 8, /* busy */ 7));

void setup() {
  Serial.begin(115200);
  epd.init(115200, true, 2, false);
  epd.setTextColor(GxEPD_BLACK);
  epd.setFont(&FreeMonoBold9pt7b);
  epd.setFullWindow();
  epd.firstPage();
  do {
    epd.fillScreen(GxEPD_WHITE);
    epd.drawRect(0, 0, 800, 480, GxEPD_BLACK);
    epd.fillRect(20, 20, 80, 40, GxEPD_BLACK);
    epd.fillCircle(700, 380, 60, GxEPD_BLACK);
    epd.setCursor(120, 45);
    epd.print("SSD1677 800x480");
  } while (epd.nextPage());
  Serial.println("SSD1677:FULL");
  epd.setPartialWindow(120, 100, 240, 40);
  epd.firstPage();
  do {
    epd.fillScreen(GxEPD_WHITE);
    epd.setCursor(124, 125);
    epd.print("partial refresh");
  } while (epd.nextPage());
  epd.hibernate();
  Serial.println("SSD1677:DRAWN");
}

void loop() { delay(1000); }
