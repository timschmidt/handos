// Prints what the original computes, one case per line, for tests/vectors.txt.
#include <iostream>
#include <sstream>
#include "sim.h"
#define private public
#define protected public
#include <helpers/AdvertDataHelpers.h>
#include <helpers/SimpleMeshTables.h>
#include <helpers/StaticPoolPacketManager.h>
#include <helpers/TransportKeyStore.h>
#include <helpers/UTF8Helpers.h>

using std::cout;
static std::string h(const std::string& s) { return s.empty() ? "-" : hex(s.data(), s.size()); }

struct Core : mesh::Mesh {
  Core(Node& n, StaticPoolPacketManager& m, SimpleMeshTables& t) : Mesh(n.radio, n.ms, n.rng, n.rtc, m, t) {}
};
struct Holder : Node {
  StaticPoolPacketManager pool;
  SimpleMeshTables tables;
  Core core;
  Holder() : Node(99), pool(4), core(*this, pool, tables) {}
  void loop() override {}
  void command(const std::string&) override {}
  mesh::LocalIdentity& id() override { return core.self_id; }
};

void vectors() {
  SimRandom rng(2026);
  auto bytes = [&](size_t n) { std::string s(n, 0); rng.random((uint8_t*)&s[0], n); return s; };
  Holder node;

  // Keys: seed, private, public.
  std::vector<mesh::LocalIdentity> ids;
  for (int i = 0; i < 4; i++) {
    struct Copy : mesh::RNG {
      std::string s;
      void random(uint8_t* d, size_t n) override { memcpy(d, s.data(), n); }
    } seed;
    seed.s = bytes(32);
    mesh::LocalIdentity id(&seed);
    uint8_t out[96];
    id.writeTo(out, 96);
    cout << "key " << h(seed.s) << " " << hex(out, 64) << " " << hex(out + 64, 32) << "\n";
    ids.push_back(id);
  }
  for (int a = 0; a < 4; a++) for (int b = a + 1; b < 4; b++) {
    uint8_t s[32];
    ids[a].calcSharedSecret(s, ids[b]);
    cout << "shared " << a << " " << b << " " << hex(s, 32) << "\n";
  }
  for (int len : {0, 1, 36, 68, 100}) {
    auto m = bytes(len);
    uint8_t sig[64];
    ids[len % 4].sign(sig, (const uint8_t*)m.data(), len);
    cout << "sign " << len % 4 << " " << h(m) << " " << hex(sig, 64) << "\n";
  }

  // Encryption: secret, plain text, result. Then decryption as the original sees it, padding included.
  for (int len : {1, 5, 15, 16, 17, 31, 32, 60, 100, 165, 168}) {
    auto k = bytes(32), p = bytes(len);
    uint8_t out[200], back[200];
    int n = mesh::Utils::encryptThenMAC((const uint8_t*)k.data(), out, (const uint8_t*)p.data(), len);
    int m = mesh::Utils::MACThenDecrypt((const uint8_t*)k.data(), back, out, n);
    cout << "seal " << h(k) << " " << h(p) << " " << hex(out, n) << " " << hex(back, m) << "\n";
  }

  // Application data of adverts: type, name, position or "-", result.
  const char* names[] = {"Ann", "Ridge Repeater", "a name that is longer than it may be", "Gr\xC3\xBC\xC3\x9F" "e vom Berg \xF0\x9F\x8F\x94\xF0\x9F\x8F\x94\xF0\x9F\x8F\x94\xF0\x9F\x8F\x94\xF0\x9F\x8F\x94"};
  for (int i = 0; i < 4; i++) for (int pos = 0; pos < 2; pos++) {
    uint8_t out[MAX_ADVERT_DATA_SIZE];
    int32_t lat = 47620500, lon = -122349300;
    AdvertDataBuilder b = pos ? AdvertDataBuilder(i + 1, names[i], lat / 1e6, lon / 1e6) : AdvertDataBuilder(i + 1, names[i]);
    int n = b.encodeTo(out);
    AdvertDataParser p(out, n);
    cout << "advert " << i + 1 << " " << h(names[i]) << " " << pos << " " << p.getIntLat() << " " << p.getIntLon() << " "
         << hex(out, n) << " " << h(p.getName()) << "\n";
  }
  for (int i = 0; i < 40; i++) {
    auto d = bytes(rng.nextInt(0, 24));
    if (!d.empty()) d[0] = (d[0] & 0xF3);
    // The original reads behind the end of short data; give it zeros there.
    std::string room = d + std::string(40, 0);
    AdvertDataParser p((const uint8_t*)room.data(), d.size());
    cout << "parseadvert " << h(d) << " " << p.isValid();
    if (p.isValid()) {
      cout << " " << (int)p.getType() << " " << p.hasLatLon() << " " << (p.hasLatLon() ? p.getIntLat() : 0) << " "
           << (p.hasLatLon() ? p.getIntLon() : 0) << " " << h(p.hasName() ? p.getName() : "");
    }
    cout << "\n";
  }

  // Packets: raw bytes, whether the original accepts them, and what it writes back, with the hash.
  for (int i = 0; i < 160; i++) {
    std::string raw = bytes(rng.nextInt(2, i % 8 ? 40 : 255));
    if (i % 4) raw[0] &= 0x3F;                                  // version 0
    int at = (raw[0] & 3) == 0 || (raw[0] & 3) == 3 ? 5 : 1;    // a believable path length
    if (i % 3 && (int)raw.size() > at) raw[at] = (raw[at] & 0xC0) | rng.nextInt(0, 7);
    std::string room = raw + std::string(300, 0);
    mesh::Packet p;
    bool ok = raw.size() > (size_t)at && node.core.tryParsePacket(&p, (const uint8_t*)room.data(), raw.size());
    cout << "packet " << h(raw) << " " << ok;
    if (ok) {
      uint8_t hash[MAX_HASH_SIZE];
      p.calculatePacketHash(hash);
      cout << " " << (int)p.getPayloadType() << " " << (int)p.path_len << " " << h(std::string((char*)p.payload, p.payload_len))
           << " " << hex(hash, MAX_HASH_SIZE);
    }
    cout << "\n";
  }

  // Region scopes: name, key, packet, code.

  for (const char* name : {"#seattle", "#de", "#a longer region name"}) {
    TransportKey key;
    TransportKeyStore store;
    store.getAutoKeyFor(1, name, key);
    mesh::Packet p;
    p.header = (PAYLOAD_TYPE_GRP_TXT << PH_TYPE_SHIFT) | ROUTE_TYPE_TRANSPORT_FLOOD;
    auto d = bytes(33);
    memcpy(p.payload, d.data(), 33);
    p.payload_len = 33;
    p.path_len = 0;
    cout << "scope " << h(name) << " " << hex(key.key, 16) << " " << h(d) << " " << key.calcTransportCode(&p) << "\n";
  }

  // Which texts the original shows.
  std::vector<std::string> texts = {
      "plain", std::string("padded\0\0\0", 9), std::string("attempt\0\x05\0", 10), std::string("attempt\0\x03\0", 10),
      std::string("attempt\0\xFF\0", 10), std::string("late\0\0\x05", 7), "tab\tline\nend\r", "bell\a", "\x1B[2J",
      "gr\xC3\xBC\xC3\x9F", "cut \xC3", "bad \xC3\x28", "lone \x80", "\xF0\x9F\x98\x80", "\xF5\x80\x80\x80", "\xC0\xAF",
      "\xED\xA0\x80", "\xE0\x80\x80", std::string("\0", 1), "\x7F"};
  for (auto& t : texts) {
    cout << "text " << h(t) << " " << mesh::isValidUtf8TextAndPadding((const uint8_t*)t.data(), t.size()) << "\n";
  }
}
