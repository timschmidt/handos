#!/usr/bin/env bash
# Build the original MeshCore as a PC program for the comparison tests of this crate.
#
#   build.sh <empty folder>
#   MESHCORE_ORIGINAL=<folder>/original cargo test -p hand-meshcore -- --include-ignored
#
# Fetches MeshCore and the Crypto and base64 libraries it uses (all MIT) at the versions the vectors were made with.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1" && cd "$1"
get() {
    [ -d "$1" ] || { git init -q "$1" && git -C "$1" fetch -q --depth 1 "https://github.com/$2" "$3" &&
        git -C "$1" checkout -q FETCH_HEAD; }
}
get src meshcore-dev/MeshCore 0ec908371c9e3e6c9244edff323990cfcf794a88
get crypto rweather/arduinolibs 37a76b8f7516568e1c575b6dc9268da1ccaac6b6
get base64 Densaugeo/base64_arduino 574949c67f25d500c204ffc12ab80d576d5bd6f2

flags="-O1 -w -fpermissive -DRP2040_PLATFORM -DMAX_CONTACTS=64 -DMAX_GROUP_CHANNELS=8 -DMAX_NEIGHBOURS=16
 -DLORA_FREQ=910.525 -DLORA_BW=62.5 -DLORA_SF=7 -DLORA_CR=5 -DLORA_TX_POWER=1
 -I$here/shims -I$here -Isrc/src -Isrc/lib/ed25519 -Icrypto/libraries/Crypto -Ibase64/src"
mkdir -p o
for f in src/lib/ed25519/*.c; do gcc -O2 -w -c "$f" -o "o/$(basename "$f").o"; done
h=src/src/helpers
for f in src/src/*.cpp $h/BaseChatMesh.cpp $h/StaticPoolPacketManager.cpp $h/AdvertDataHelpers.cpp $h/TxtDataHelpers.cpp \
    $h/TransportKeyStore.cpp $h/RegionMap.cpp $h/ClientACL.cpp $h/CommonCLI.cpp $h/IdentityStore.cpp \
    $h/CommonRadioPrefs.cpp $h/CommonGpsPrefs.cpp $h/ConfigSerializer.cpp $h/DynamicConfigSerializer.cpp $h/RoutingPolicy.cpp \
    crypto/libraries/Crypto/{AES128,AESCommon,BlockCipher,Crypto,SHA256,SHA512,Hash,Ed25519,Curve25519,BigNumberUtil}.cpp \
    "$here/main.cpp" "$here/vectors.cpp"; do
    [ -f "$f" ] || continue
    g++ -std=c++17 $flags -c "$f" -o "o/$(basename "$f").o"
done
for role in repeater room_server; do
    g++ -std=c++17 $flags -DMyMesh=Mesh_$role -DServer=Server_$role -DSERVER_HEADER='"MyMesh.h"' \
        -DMAKE=$([ $role = repeater ] && echo makeRepeater || echo makeRoom) -Isrc/examples/simple_$role \
        -c "$here/server.cpp" -o "o/server_$role.o"
    g++ -std=c++17 $flags -DMyMesh=Mesh_$role -c src/examples/simple_$role/MyMesh.cpp -o "o/$role.o"
done
g++ o/*.o -o original
