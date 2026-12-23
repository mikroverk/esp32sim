#include <Arduino.h>
#include <SPI.h>
#include <U8g2lib.h>

// An ST7920 128x64 module in serial mode (PSB low): E = SCLK 12, R/W = SID 11, RS = CS 10.
// The `sw` build toggles the three pins; the `hw` build drives SCLK and SID from SPI2 on the S3's
// default FSPI pins and holds CS high with a GPIO, since the ST7920's CS is active high.
#ifdef ST7920_HW_SPI
U8G2_ST7920_128X64_F_HW_SPI lcd(U8G2_R0, /* cs */ 10);
#else
U8G2_ST7920_128X64_F_SW_SPI lcd(U8G2_R0, /* clock */ 12, /* data */ 11, /* cs */ 10);
#endif

void setup() {
  Serial.begin(115200);
  lcd.begin();
  lcd.clearBuffer();
  lcd.drawFrame(0, 0, 128, 64);
  lcd.drawBox(4, 4, 20, 20);
  lcd.drawDisc(96, 40, 14);
  lcd.drawHLine(0, 31, 128);
  lcd.setFont(u8g2_font_6x10_tf);
  lcd.drawStr(30, 18, "ST7920");
  lcd.drawStr(30, 52, "128x64 serial");
  lcd.sendBuffer();
  Serial.println("ST7920:DRAWN");
}

void loop() { delay(1000); }
