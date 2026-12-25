#pragma once
#include <ctime>
#include <cstdint>
class DateTime {
  uint32_t t;
  struct tm v;
public:
  DateTime(uint32_t unix = 0) : t(unix) { time_t s = unix; gmtime_r(&s, &v); }
  int hour() const { return v.tm_hour; }
  int minute() const { return v.tm_min; }
  int second() const { return v.tm_sec; }
  int day() const { return v.tm_mday; }
  int month() const { return v.tm_mon + 1; }
  int year() const { return v.tm_year + 1900; }
  uint32_t unixtime() const { return t; }
};
