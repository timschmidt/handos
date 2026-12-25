#pragma once
#include <Mesh.h>
#include <helpers/SensorManager.h>
#include "sim.h"
extern SimBoard board;
extern SimRadio radio_driver;
extern SimClock rtc_clock;
extern SensorManager sensors;
mesh::LocalIdentity radio_new_identity();
