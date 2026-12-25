// Runs nodes made of original MeshCore code, and prints test vectors made by it. Speaks lines on stdin and stdout.
#include <helpers/BaseChatMesh.h>
#include <helpers/SensorManager.h>
#include <helpers/SimpleMeshTables.h>
#include <helpers/StaticPoolPacketManager.h>
#include <helpers/TransportKeyStore.h>
#include <helpers/AdvertDataHelpers.h>
#include <iostream>
#include <sstream>
#include "sim.h"
#include "FS.h"
#include "RNG.h"

static uint32_t now_ms = 0;
uint32_t millis() { return now_ms; }
Stream Serial;
long random(long, long) { __builtin_trap(); }
void randomSeed(long) {}
fs::FS LittleFS;
RNGClass RNG;
void RNGClass::rand(uint8_t*, size_t) { __builtin_trap(); }
SimBoard board;
SimRadio radio_driver;
SimClock rtc_clock;
SensorManager sensors;
mesh::LocalIdentity radio_new_identity() { __builtin_trap(); }

std::string hex(const void* p, size_t n) {
  std::string s;
  char t[3];
  for (size_t i = 0; i < n; i++) { sprintf(t, "%02x", ((const uint8_t*)p)[i]); s += t; }
  return s;
}
static std::string unhex(const std::string& s) {
  std::string r;
  for (size_t i = 0; i + 1 < s.size(); i += 2) r += (char)strtol(s.substr(i, 2).c_str(), 0, 16);
  return r;
}

// The base of every MeshCore companion, with the smallest possible application on top.
struct Chat : BaseChatMesh {
  Node& n;
  uint32_t expected = 0;
  ContactInfo* expected_from = NULL;
  uint32_t trace_tag = 0;
  bool scoped = false;
  TransportKey scope;

  Chat(Node& n, StaticPoolPacketManager& m, SimpleMeshTables& t) : BaseChatMesh(n.radio, n.ms, n.rng, n.rtc, m, t), n(n) {}

  void event(const std::string& s) { n.events.push_back(s); }
  static std::string who(const ContactInfo& c) { return hex(c.id.pub_key, 4); }

  void sendFloodScoped(const ContactInfo&, mesh::Packet* p, uint32_t d = 0) override { flood(p, d); }
  void sendFloodScoped(const mesh::GroupChannel&, mesh::Packet* p, uint32_t d = 0) override { flood(p, d); }
  void flood(mesh::Packet* p, uint32_t d) {
    if (scoped) {
      uint16_t codes[2] = {scope.calcTransportCode(p), 0};
      sendFlood(p, codes, d);
    } else {
      sendFlood(p, d);
    }
  }

  void onDiscoveredContact(ContactInfo& c, bool, uint8_t len, const uint8_t*) override {
    event("advert " + who(c) + " " + std::to_string(c.type) + " " + std::to_string(len) + " " + c.name);
  }
  ContactInfo* processAck(const uint8_t* d) override {
    if (expected && memcmp(d, &expected, 4) == 0) {
      expected = 0;
      event("delivered " + who(*expected_from));
      return expected_from;
    }
    return checkConnectionsAck(d);
  }
  void onContactPathUpdated(const ContactInfo& c) override {
    event("path " + who(c) + " " + std::to_string(c.out_path_len) + " " + hex(c.out_path, c.out_path_len & 63));
  }
  void onMessageRecv(const ContactInfo& c, mesh::Packet* p, uint32_t ts, const char* t) override {
    event("text " + who(c) + " " + (p->isRouteFlood() ? "flood" : "direct") + " " + std::to_string(ts) + " " + t);
  }
  void onCommandDataRecv(const ContactInfo& c, mesh::Packet*, uint32_t, const char* t) override {
    event("command " + who(c) + " " + t);
  }
  void onCLICommandRecv(const ContactInfo&, mesh::Packet*, uint32_t, const char*, char*) override {}
  void onSignedMessageRecv(const ContactInfo& c, mesh::Packet*, uint32_t ts, const uint8_t* by, const char* t) override {
    event("post " + who(c) + " " + hex(by, 4) + " " + std::to_string(ts) + " " + t);
  }
  uint32_t calcFloodTimeoutMillisFor(uint32_t t) const override { return 500 + 16 * t; }
  uint32_t calcDirectTimeoutMillisFor(uint32_t t, uint8_t len) const override { return 500 + (t * 6 + 250) * ((len & 63) + 1); }
  void onSendTimeout() override { event("timeout"); }
  void onChannelMessageRecv(const mesh::GroupChannel& c, mesh::Packet*, uint32_t ts, const char* t) override {
    event("channel " + hex(c.hash, 1) + " " + std::to_string(ts) + " " + t);
  }
  void onChannelDataRecv(const mesh::GroupChannel& c, mesh::Packet*, uint16_t type, const uint8_t* d, size_t len) override {
    event("data " + hex(c.hash, 1) + " " + std::to_string(type) + " " + hex(d, len));
  }
  // As the companion firmware does for a telemetry request: the tag, then a voltage.
  uint8_t onContactRequest(const ContactInfo&, uint32_t ts, const uint8_t* d, uint8_t, uint8_t* reply) override {
    if (d[0] != 3) return 0;
    memcpy(reply, &ts, 4);
    const uint8_t volt[] = {1, 116, 0x01, 0x91};
    memcpy(reply + 4, volt, 4);
    return 8;
  }
  void onContactResponse(const ContactInfo& c, const uint8_t* d, uint8_t len) override {
    event("response " + who(c) + " " + hex(d, len));
  }
  void onTraceRecv(mesh::Packet* p, uint32_t tag, uint32_t, uint8_t, const uint8_t* snrs, const uint8_t* hashes, uint8_t len) override {
    event("trace " + std::to_string(tag) + " " + hex(snrs, p->path_len) + " " + hex(hashes, len));
  }
  void onControlDataRecv(mesh::Packet* p) override { event("control " + hex(p->payload, p->payload_len)); }

  ContactInfo* find(const std::string& h) { auto k = unhex(h); return lookupContactByPubKey((const uint8_t*)k.data(), k.size()); }

  void run(const std::string& line) {
    std::istringstream in(line);
    std::string c, a, b, rest;
    in >> c;
    uint32_t t;
    if (c == "advert") {
      in >> a;
      double lat, lon;
      auto p = in >> lat >> lon ? createSelfAdvert(name.c_str(), lat, lon) : createSelfAdvert(name.c_str());
      if (a == "flood") sendFlood(p); else sendZeroHop(p);
    } else if (c == "channel") {
      in >> a >> b;
      addChannel(a.c_str(), b.c_str());
    } else if (c == "scope") {
      in >> a;
      TransportKeyStore s;
      s.getAutoKeyFor(1, a.c_str(), scope);
      scoped = true;
    } else if (c == "say") {
      int i;
      in >> i;
      std::getline(in >> std::ws, rest);
      ChannelDetails d;
      getChannel(i, d);
      sendGroupMessage(getRTCClock()->getCurrentTime(), d.channel, name.c_str(), rest.c_str(), rest.size());
    } else if (c == "data") {
      int i, type;
      in >> i >> type >> a;
      ChannelDetails d;
      getChannel(i, d);
      auto v = unhex(a);
      sendGroupData(d.channel, NULL, OUT_PATH_UNKNOWN, type, (const uint8_t*)v.data(), v.size());
    } else {
      in >> a;
      ContactInfo* to = find(a);
      if (!to) { event("unknown"); return; }
      if (c == "text") {
        int attempt;
        uint32_t ts;
        in >> attempt >> ts;
        std::getline(in >> std::ws, rest);
        if (!ts) ts = getRTCClock()->getCurrentTimeUnique();
        sendMessage(*to, ts, attempt, rest.c_str(), expected, t);
        expected_from = to;
      } else if (c == "login") {
        in >> b;
        sendLogin(*to, b.c_str(), t);
      } else if (c == "request") {
        int type;
        in >> type;
        uint32_t tag;
        sendRequest(*to, (uint8_t)type, tag, t);
      } else if (c == "trace") {
        in >> b;
        auto h = unhex(b);
        sendDirect(createTrace(7, 0, 0), (const uint8_t*)h.data(), h.size());
      } else if (c == "forget") {
        resetPathTo(*to);
      } else {
        event("?");
      }
    }
  }
  std::string name;
};

struct Companion : Node {
  StaticPoolPacketManager pool;
  SimpleMeshTables tables;
  Chat chat;
  Companion(uint64_t seed, const uint8_t* key, const char* name) : Node(seed), pool(16), chat(*this, pool, tables) {
    chat.self_id.readFrom(key, 96);
    chat.name = name;
    chat.begin();
  }
  void loop() override { chat.loop(); }
  void command(const std::string& c) override { chat.run(c); }
  mesh::LocalIdentity& id() override { return chat.self_id; }
};
Node* makeCompanion(uint64_t seed, const uint8_t* key, const char* name) { return new Companion(seed, key, name); }

// The key pair the original makes from a seed, in the order readFrom() wants: private 64, public 32.
static std::string keys(const std::string& seed) {
  struct Fixed : mesh::RNG {
    const std::string& s;
    Fixed(const std::string& s) : s(s) {}
    void random(uint8_t* d, size_t n) override { memcpy(d, s.data(), n); }
  } fixed(seed);
  mesh::LocalIdentity id(&fixed);
  uint8_t out[96];
  id.writeTo(out, 96);
  return std::string((char*)out, 96);
}

void vectors();

int main(int argc, char** argv) {
  if (argc > 1) { vectors(); return 0; }
  std::vector<Node*> nodes;
  std::string line;
  while (std::getline(std::cin, line)) {
    std::istringstream in(line);
    std::string c, a, b;
    in >> c;
    size_t i;
    if (c == "node") {
      in >> a >> b;
      auto k = keys(unhex(b));
      std::getline(in >> std::ws, c);
      auto make = a == "companion" ? makeCompanion : a == "repeater" ? makeRepeater : makeRoom;
      nodes.push_back(make(nodes.size() + 1, (const uint8_t*)k.data(), c.c_str()));
      std::cout << "key " << hex(k.data() + 64, 32) << "\n";
    } else if (c == "time") {
      in >> now_ms;
      // Twice: the first round may finish a transmission, the second starts the next one.
      for (int r = 0; r < 2; r++) for (auto n : nodes) n->loop();
    } else if (c == "rx") {
      float snr;
      in >> i >> snr >> a;
      nodes.at(i)->radio.in.push_back({unhex(a), snr / 4});
    } else if (c == "sent") {
      in >> i;
      nodes.at(i)->radio.sending = false;
    } else if (c == "busy") {
      bool v;
      in >> i >> v;
      nodes.at(i)->radio.busy = v;
    } else if (c == "do") {
      in >> i;
      std::getline(in >> std::ws, a);
      nodes.at(i)->command(a);
    }
    for (size_t j = 0; j < nodes.size(); j++) {
      auto n = nodes[j];
      if (n->radio.started) { n->radio.started = false; std::cout << "tx " << j << " " << hex(n->radio.out.data(), n->radio.out.size()) << "\n"; }
      for (auto& e : n->events) std::cout << "ev " << j << " " << e << "\n";
      n->events.clear();
    }
    std::cout << "." << std::endl;
  }
}
