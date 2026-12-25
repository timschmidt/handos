// A file system that is always empty and forgets everything.
#pragma once
#include "Arduino.h"
namespace fs {
struct File : Stream {
  using Stream::read;
  int read(uint8_t*, size_t) { return 0; }
  void close() {}
  size_t size() { return 0; }
  bool seek(uint32_t) { return false; }
  operator bool() const { return false; }
};
struct FS {
  bool exists(const char*) { return false; }
  bool remove(const char*) { return true; }
  bool mkdir(const char*) { return true; }
  bool format() { return true; }
  bool rename(const char*, const char*) { return true; }
  File open(const char*, const char* = "r", bool = false) { return File(); }
};
}  // namespace fs
using fs::File;
