// Exercises what `--board m5stack-basic` models: the ILI9342C, the three buttons and the IP5306.
#include <M5Unified.h>

static int presses[3];

static void drawCounts() {
  M5.Display.setTextColor(TFT_WHITE, TFT_BLACK);
  M5.Display.setCursor(20, 150);
  M5.Display.printf("A:%d B:%d C:%d", presses[0], presses[1], presses[2]);
}

void setup() {
  auto cfg = M5.config();
  cfg.serial_baudrate = 115200;
  M5.begin(cfg);
  M5.Display.setTextSize(2);
  M5.Display.fillScreen(TFT_BLACK);
  M5.Display.fillRect(0, 0, 40, 40, TFT_RED);        // top left
  M5.Display.fillRect(280, 0, 40, 40, TFT_GREEN);    // top right
  M5.Display.fillRect(0, 200, 40, 40, TFT_BLUE);     // bottom left
  M5.Display.fillRect(280, 200, 40, 40, TFT_WHITE);  // bottom right
  M5.Display.setCursor(20, 100);
  M5.Display.printf("board %d  %dx%d", (int)M5.getBoard(), (int)M5.Display.width(), (int)M5.Display.height());
  drawCounts();
  Serial.printf("board=%d size=%dx%d battery=%d charging=%d ip5306=%d\n", (int)M5.getBoard(),
                (int)M5.Display.width(), (int)M5.Display.height(), (int)M5.Power.getBatteryLevel(),
                (int)M5.Power.isCharging(), (int)M5.In_I2C.scanID(0x75));
  for (int r : {0x00, 0x01, 0x02, 0x20, 0x21, 0x22, 0x23, 0x24, 0x70, 0x71, 0x72, 0x77, 0x78})
    Serial.printf("ip5306 %02x=%02x\n", r, M5.In_I2C.readRegister8(0x75, r, 400000));
  uint16_t px[4] = {M5.Display.readPixel(5, 5), M5.Display.readPixel(300, 5), M5.Display.readPixel(5, 220), M5.Display.readPixel(300, 220)};
  Serial.printf("readback %04x %04x %04x %04x\n", px[0], px[1], px[2], px[3]);
  Serial.println("ready");
}

void loop() {
  M5.update();
  m5::Button_Class *buttons[] = {&M5.BtnA, &M5.BtnB, &M5.BtnC};
  for (int i = 0; i < 3; i++) {
    if (!buttons[i]->wasPressed()) continue;
    presses[i]++;
    Serial.printf("button %c\n", 'A' + i);
    drawCounts();
  }
  delay(5);
}
