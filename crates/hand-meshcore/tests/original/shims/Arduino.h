// The little of Arduino that MeshCore's portable files use, for a PC. Written for this test, not taken from Arduino.
#pragma once
#include <algorithm>
#include <cmath>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <strings.h>
#include <string>

using std::isnan;
template <class A, class B> auto max(A a, B b) -> decltype(a + b) { return a > b ? a : b; }
template <class A, class B> auto min(A a, B b) -> decltype(a + b) { return a < b ? a : b; }
#define DEC 10
#define HEX 16
#define PROGMEM
#define F(s) (s)
#define HIGH 1
#define LOW 0
#define constrain(x, lo, hi) ((x) < (lo) ? (lo) : ((x) > (hi) ? (hi) : (x)))
typedef uint8_t byte;

uint32_t millis();
inline void delay(uint32_t) {}
long random(long lo, long hi = 0);
void randomSeed(long);
inline char* itoa(int v, char* out, int base) { sprintf(out, base == 16 ? "%x" : "%d", v); return out; }
inline char* ltoa(long v, char* out, int base) { sprintf(out, base == 16 ? "%lx" : "%ld", v); return out; }
inline char* ultoa(unsigned long v, char* out, int base) { sprintf(out, base == 16 ? "%lx" : "%lu", v); return out; }

struct Print {
  virtual size_t write(uint8_t) { return 1; }
  virtual size_t write(const uint8_t* p, size_t n) { for (size_t i = 0; i < n; i++) write(p[i]); return n; }
  template <class T> size_t print(const T&, int = 10) { return 0; }
  template <class T> size_t println(const T&, int = 10) { return 0; }
  size_t println() { return 0; }
  size_t printf(const char*, ...) { return 0; }
  virtual void flush() {}
  virtual ~Print() {}
};
struct Stream : Print {
  virtual int available() { return 0; }
  virtual int read() { return -1; }
  virtual int peek() { return -1; }
  size_t readBytes(uint8_t*, size_t) { return 0; }
  size_t readBytes(char*, size_t) { return 0; }
  operator bool() const { return false; }
};
extern Stream Serial;
