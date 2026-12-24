#!/bin/bash
# build-arduino.sh: this repository's busy-poll sketch with Arduino-ESP32 3.3.5, classic ESP32 and S3, into $WL_DIR
set -e
W=${WL_DIR:?}; mkdir -p "$W/busy_poll"; cp "$(dirname "$0")/../../../examples/arduino-busy-poll/src/main.cpp" "$W/busy_poll/busy_poll.ino"
arduino-cli compile -b esp32:esp32:esp32 --output-dir "$W/busy_poll-esp32" "$W/busy_poll"
arduino-cli compile -b esp32:esp32:esp32s3 --output-dir "$W/busy_poll-esp32s3" "$W/busy_poll"
