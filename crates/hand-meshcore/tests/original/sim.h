// Radio, clocks and randomness for original MeshCore nodes that live in a simulation.
#pragma once
#include <Arduino.h>
#include <Mesh.h>
#include <deque>
#include <string>
#include <vector>

#define RADIO_PRESET_MAX 8

struct SimRandom : mesh::RNG {
  uint64_t s;
  SimRandom(uint64_t seed = 1) : s(seed * 0x9E3779B97F4A7C15ull + 1) {}
  void random(uint8_t* d, size_t n) override {
    while (n--) { s ^= s << 13; s ^= s >> 7; s ^= s << 17; *d++ = s >> 32; }
  }
};
struct SimMillis : mesh::MillisecondClock {
  unsigned long getMillis() override { return millis(); }
};
#define UNIX_BASE 1800000000u
struct SimClock : mesh::RTCClock {
  uint32_t getCurrentTime() override { return UNIX_BASE + millis() / 1000; }
  void setCurrentTime(uint32_t) override {}
};
struct SimBoard : mesh::MainBoard {
  uint16_t getBattMilliVolts() override { return 4012; }
  const char* getManufacturerName() const override { return "simulated"; }
  void reboot() override {}
  template <class T> void attachDynamicPrefs(T&&) {}
  uint8_t getStartupReason() const override { return 0; }
};

// SF7, 62.5 kHz, 4/5, preamble 32, explicit header, CRC: Semtech's formula with everything filled in.
inline uint32_t airtimeUs(int len) {
  int blocks = (8 * len + 16 + 20 + 8 - 28 + 27) / 28;
  return (4 * (32 + 8 + blocks * 5) + 17) * 512;
}

struct SimRadio : mesh::Radio {
  std::deque<std::pair<std::string, float>> in;
  std::string out;
  bool started = false, sending = false, busy = false;
  float snr = 0, rssi = -90;
  uint32_t n_recv = 0, n_sent = 0;

  int recvRaw(uint8_t* b, int sz) override {
    if (sending || in.empty()) return 0;
    auto p = in.front();
    in.pop_front();
    snr = p.second;
    n_recv++;
    memcpy(b, p.first.data(), p.first.size());
    return p.first.size();
  }
  uint32_t getEstAirtimeFor(int len) override { return airtimeUs(len) / 1000; }
  float packetScore(float, int) override { return 1; }
  bool startSendRaw(const uint8_t* b, int len) override {
    out.assign((const char*)b, len);
    started = sending = true;
    return true;
  }
  bool isSendComplete() override { return !sending; }
  void onSendFinished() override { sending = false; n_sent++; }
  bool isInRecvMode() const override { return !sending; }
  bool isReceiving() override { return busy; }
  float getLastRSSI() const override { return rssi; }
  float getLastSNR() const override { return snr; }

  // What the example firmwares ask of their radio driver.
  uint32_t getPacketsRecv() { return n_recv; }
  uint32_t getPacketsSent() { return n_sent; }
  uint32_t getPacketsRecvErrors() { return 0; }
  void resetStats() {}
  void setParams(float, float, uint8_t, uint8_t) {}
  void setTxPower(int8_t) {}
  bool setRxBoostedGainMode(bool) { return true; }
  bool getRxBoostedGainMode() { return false; }
  template <class... A> bool configSideDetectors(A...) { return false; }
};

struct Node {
  SimRadio radio;
  SimRandom rng;
  SimMillis ms;
  SimClock rtc;
  std::vector<std::string> events;
  Node(uint64_t seed) : rng(seed) {}
  virtual ~Node() {}
  virtual void loop() = 0;
  virtual void command(const std::string&) = 0;
  virtual mesh::LocalIdentity& id() = 0;
};
Node* makeCompanion(uint64_t seed, const uint8_t* key, const char* name);
Node* makeRepeater(uint64_t seed, const uint8_t* key, const char* name);
Node* makeRoom(uint64_t seed, const uint8_t* key, const char* name);
std::string hex(const void* p, size_t n);
