// The original repeater or room server firmware, unchanged, as one node. Compiled once for each.
#include SERVER_HEADER
#include <helpers/SimpleMeshTables.h>
#include "sim.h"

struct Server : Node {
  SimpleMeshTables tables;
  SimBoard board;
  MyMesh mesh;
  Server(uint64_t seed, const uint8_t* key, const char* name) : Node(seed), mesh(board, radio, ms, rng, rtc, tables) {
    mesh.self_id.readFrom(key, 96);
    mesh.begin(&LittleFS);
    command(std::string("set name ") + name);
    // Few adverts by itself; the test asks for them. With both timers off, a repeater hides from discovery.
    command("set advert.interval 0");
  }
  void loop() override { mesh.loop(); }
  void command(const std::string& c) override {
    char in[200], reply[400] = {0};
    snprintf(in, sizeof in, "%s", c.c_str());
    mesh.handleCommand(0, in, reply);
    if (reply[0]) events.push_back(std::string("reply ") + reply);
  }
  mesh::LocalIdentity& id() override { return mesh.self_id; }
};
Node* MAKE(uint64_t seed, const uint8_t* key, const char* name) { return new Server(seed, key, name); }
