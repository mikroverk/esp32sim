// SPDX-License-Identifier: MIT
#include <Arduino.h>
#include <HWCDC.h>
#include <M5Cardputer.h>
#include <stdarg.h>

namespace {
constexpr uint32_t i2c_hz = 100000;
constexpr uint8_t keypad_address = 0x34;
constexpr uint8_t keypad_irq = 11;
constexpr uint8_t codec_address = 0x18;
constexpr uint8_t bmi270_id = 0x24;
constexpr uint8_t tone_volume = 64;
constexpr unsigned tone_hz = 1000;
constexpr unsigned tone_ms = 240;
constexpr int patch_x = 108;
constexpr int patch_y = 100;
constexpr uint16_t patch[] = {TFT_RED, TFT_GREEN, TFT_BLUE, TFT_WHITE};

HWCDC usb;
uint16_t held[4];
bool g0;
uint8_t imu_address;

struct KeypadSnapshot {
    uint8_t low[4] = {};
    uint8_t pullup[3] = {};
    bool low_ok = true;
    bool pullup_ok = true;
    int irq;
};
KeypadSnapshot boot_keypad;

void report(const char* format, ...) {
    char line[176];
    va_list args;
    va_start(args, format);
    vsnprintf(line, sizeof line, format, args);
    va_end(args);
    Serial0.println(line);
    usb.println(line);
}

bool probe(uint8_t address, uint8_t reg, uint8_t* data, size_t size) {
    return M5.In_I2C.readRegister(address, reg, data, size, i2c_hz);
}

KeypadSnapshot read_keypad() {
    KeypadSnapshot result;
    for (unsigned i = 0; i < sizeof result.low; ++i) {
        result.low_ok &= probe(keypad_address, i, &result.low[i], 1);
    }
    for (unsigned i = 0; i < sizeof result.pullup; ++i) {
        result.pullup_ok &= probe(keypad_address, 0x2c + i, &result.pullup[i], 1);
    }
    result.irq = digitalRead(keypad_irq);
    return result;
}

void report_keypad(const char* phase, const KeypadSnapshot& keypad) {
    report("ADV tca phase=%s low_ok=%d regs00=%02x,%02x,%02x,%02x pullup_ok=%d regs2c=%02x,%02x,%02x irq=%d",
           phase, keypad.low_ok, keypad.low[0], keypad.low[1], keypad.low[2], keypad.low[3],
           keypad.pullup_ok, keypad.pullup[0], keypad.pullup[1], keypad.pullup[2], keypad.irq);
}

void read_imu() {
    // BMI270 data 0x0c–0x17 is little-endian accel XYZ followed by gyro XYZ.
    uint8_t raw[12] = {};
    bool raw_ok = imu_address && probe(imu_address, 0x0c, raw, sizeof raw);
    int16_t axes[6];
    for (unsigned i = 0; i < 6; ++i) {
        axes[i] = static_cast<int16_t>(raw[2 * i] | (uint16_t(raw[2 * i + 1]) << 8));
    }
    m5::imu_data_t sample = {};
    const bool enabled = M5.Imu.isEnabled();
    const bool fresh = enabled && M5.Imu.update();
    if (enabled) M5.Imu.getImuData(&sample);
    report("ADV imu enabled=%d fresh=%d raw_ok=%d raw=%d,%d,%d,%d,%d,%d accel=%.3f,%.3f,%.3f gyro=%.3f,%.3f,%.3f",
           enabled, fresh, raw_ok, axes[0], axes[1], axes[2], axes[3], axes[4], axes[5],
           sample.accel.x, sample.accel.y, sample.accel.z, sample.gyro.x, sample.gyro.y, sample.gyro.z);
}

void snapshot() {
    report("ADV target adv=%d flash=%lu psram=%lu",
           M5.getBoard() == m5::board_t::board_M5CardputerADV,
           static_cast<unsigned long>(ESP.getFlashChipSize()),
           static_cast<unsigned long>(ESP.getPsramSize()));
    uint8_t codec_msb = 0, codec_lsb = 0;
    bool found_msb = probe(codec_address, 0xfd, &codec_msb, 1);
    bool found_lsb = probe(codec_address, 0xfe, &codec_lsb, 1);
    report("ADV codec addr=18 ack=%d id=%02x%02x", found_msb && found_lsb, codec_msb, codec_lsb);
    // ES8311 datasheet §5 Figure 1b: one byte per read transaction.
    uint8_t codec_burst[2] = {};
    const bool found_burst = probe(codec_address, 0xfd, codec_burst, sizeof codec_burst);
    report("ADV codec-burst addr=18 ack=%d data=%02x%02x", found_burst, codec_burst[0], codec_burst[1]);

    imu_address = 0;
    for (uint8_t address = 0x68; address <= 0x69; ++address) {
        uint8_t id = 0;
        bool found = probe(address, 0x00, &id, 1);
        report("ADV bmi addr=%02x ack=%d id=%02x", address, found, id);
        if (found && id == bmi270_id) imu_address = address;
    }
    const auto& display = M5Cardputer.Display;
    report("ADV display width=%d height=%d rotation=%u", int(display.width()), int(display.height()),
           unsigned(display.getRotation()));
    report_keypad("boot", boot_keypad);
    report_keypad("ready", read_keypad());
    read_imu();
    report("ADV snapshot-end");
}

void draw_pattern() {
    auto& display = M5Cardputer.Display;
    display.startWrite();
    display.fillScreen(TFT_BLACK);
    display.drawRect(0, 0, 240, 135, TFT_WHITE);
    display.fillRect(2, 2, 32, 32, TFT_RED);
    display.fillRect(206, 2, 32, 32, TFT_GREEN);
    display.fillRect(2, 101, 32, 32, TFT_BLUE);
    display.fillRect(206, 101, 32, 32, TFT_YELLOW);
    display.setTextColor(TFT_WHITE, TFT_BLACK);
    display.setTextSize(2);
    display.setCursor(45, 51);
    display.print("Cardputer ADV");
    display.setTextSize(1);
    display.setCursor(66, 77);
    display.print("LCD / keyboard / audio");
    for (unsigned i = 0; i < 4; ++i) {
        display.fillRect(patch_x + 6 * i, patch_y, 6, 6, patch[i]);
    }
    display.endWrite();
}

void read_pattern() {
    m5gfx::rgb565_t pixels[24] = {};
    M5Cardputer.Display.readRect(patch_x, patch_y, 24, 1, pixels);
    unsigned mismatches = 0;
    for (unsigned i = 0; i < 24; ++i) mismatches += pixels[i].raw != patch[i / 6];
    report("ADV gram count=24 mismatches=%u colors=%04x,%04x,%04x,%04x",
           mismatches, pixels[0].raw, pixels[6].raw, pixels[12].raw, pixels[18].raw);
}

void read_keys() {
    uint16_t pressed[4] = {};
    for (const auto& key : M5Cardputer.Keyboard.keyList()) {
        if (unsigned(key.x) < 14 && unsigned(key.y) < 4) pressed[key.y] |= uint16_t(1) << key.x;
    }
    for (unsigned row = 0; row < 4; ++row) {
        uint16_t changed = held[row] ^ pressed[row];
        if (!changed) continue;
        for (unsigned col = 0; col < 14; ++col) {
            const uint16_t bit = uint16_t(1) << col;
            if (changed & bit) report("ADV key row=%u col=%u down=%d", row, col, bool(pressed[row] & bit));
        }
        held[row] = pressed[row];
    }
    const bool down = M5Cardputer.BtnA.isPressed();
    if (g0 != down) {
        g0 = down;
        report("ADV g0 down=%d", down);
    }
}

void command(int byte) {
    switch (byte) {
    case '?': snapshot(); break;
    case 'i': read_imu(); break;
    case 'd': read_pattern(); break;
    case 't': {
        auto& speaker = M5Cardputer.Speaker;
        const bool accepted = speaker.tone(tone_hz, tone_ms);
        report("ADV tone ok=%d hz=%u ms=%u rate=%lu", accepted, tone_hz, tone_ms,
               static_cast<unsigned long>(speaker.config().sample_rate));
        break;
    }
    }
}
}

void setup() {
    Serial0.begin(115200);
    usb.setTxTimeoutMs(5);
    usb.begin();
    auto config = M5.config();
    config.internal_mic = false;
    config.external_display_value = 0;
    config.output_power = false;
    M5Cardputer.begin(config, false);
    pinMode(keypad_irq, INPUT);
    boot_keypad = read_keypad();
    M5Cardputer.Keyboard.begin();

    auto& display = M5Cardputer.Display;
    if (display.width() < display.height()) display.setRotation((display.getRotation() + 1) % 4);
    draw_pattern();
    M5Cardputer.Speaker.setVolume(tone_volume);
    snapshot();
    report("ADV ready");
}

void loop() {
    M5Cardputer.update();
    M5Cardputer.Keyboard.updateKeyList();
    read_keys();
    if (usb.available()) command(usb.read());
    if (Serial0.available()) command(Serial0.read());
    delay(2);
}
