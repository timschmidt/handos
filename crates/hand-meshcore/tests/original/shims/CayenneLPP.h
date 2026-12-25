// Just enough to answer a telemetry request: channel, type 116 (voltage), hundredths of a volt.
#pragma once
#include <cstdint>
#include <cstring>
#define LPP_VOLTAGE 116
class CayenneLPP {
  uint8_t buf[256];
  uint8_t n = 0;
public:
  CayenneLPP(uint8_t) {}
  void reset() { n = 0; }
  uint8_t getSize() { return n; }
  uint8_t* getBuffer() { return buf; }
  uint8_t copy(uint8_t* d) { memcpy(d, buf, n); return n; }
  uint8_t addVoltage(uint8_t ch, float v) {
    uint16_t c = v * 100 + 0.5f;
    buf[n++] = ch; buf[n++] = LPP_VOLTAGE; buf[n++] = c >> 8; buf[n++] = c;
    return n;
  }
  uint8_t addTemperature(uint8_t, float) { return n; }
  uint8_t addGPS(uint8_t, float, float, float) { return n; }
};
