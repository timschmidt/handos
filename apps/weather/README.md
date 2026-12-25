# Weather: the server

This app asks one server, and only when you press Update. You choose the server under Set up; none is built in. It must have a certificate (https).

**What to type under Server**

| You have | You type |
|---|---|
| Open-Meteo on a server of your own | `weather.example.org` |
| The same under another path | `example.org/weather` |
| A service that wants a key | `weather.example.org?apikey=your-key` |

The app adds `/v1/forecast` unless `/v1/` is there already. The key stays in the app's data on the device. It is sent to this server only, and is not in the source.

**What the server learns:** the place, rounded to a tenth of a degree (about 10 km), and your internet address.

**What it is asked**

    GET /v1/forecast?latitude=38.9&longitude=-77.0
        &current=temperature_2m,weather_code,wind_speed_10m
        &daily=weather_code,temperature_2m_max,temperature_2m_min
        &timezone=auto

**What it has to answer**, as Open-Meteo does; anything more is left out:

    {
      "current": {
        "temperature_2m": 5.2,
        "weather_code": 61,
        "wind_speed_10m": 13.4
      },
      "daily": {
        "time": ["2026-12-24", "2026-12-25"],
        "weather_code": [61, 3],
        "temperature_2m_max": [6.4, 4.0],
        "temperature_2m_min": [1.1, -1.4]
      }
    }

Temperatures are in °C, wind in km/h, and the codes are those of the WMO (0 clear, 61 rain, 71 snow).
