// Stands in for the RNG of the Crypto library, which only its key generation needs.
#pragma once
#include <cstddef>
#include <cstdint>
struct RNGClass { void rand(uint8_t*, size_t); };
extern RNGClass RNG;
