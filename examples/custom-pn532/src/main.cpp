#include <Arduino.h>
#include <Wire.h>
#include <Adafruit_PN532.h>

Adafruit_PN532 nfc(255, 255);
void setup() {
  Serial.begin(115200);
  Wire.begin(4, 5);
  nfc.begin();
  uint32_t version = nfc.getFirmwareVersion();
  Serial.printf("FW:%08lX\n", (unsigned long)version);
  if (!version || !nfc.SAMConfig()) { Serial.println("INIT FAIL"); return; }
  uint8_t uid[7], length = 0;
  if (!nfc.readPassiveTargetID(PN532_MIFARE_ISO14443A, uid, &length, 1000)) { Serial.println("NO TAG"); return; }
  Serial.print("UID:");
  for (uint8_t i = 0; i < length; ++i) Serial.printf("%02X", uid[i]);
  Serial.println();
}
void loop() { delay(1000); }
