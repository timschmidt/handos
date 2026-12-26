//! Made by `cargo xtask zones` from tz database 2026f (public domain). Do not edit.

use super::Place;

/// By the name of the city.
#[rustfmt::skip]
pub static PLACES: &[Place] = &[
    Place { zone: 0, country: 58, lat: 532, lon: -403 }, // Africa/Abidjan
    Place { zone: 1, country: 84, lat: 555, lon: -22 }, // Africa/Accra
    Place { zone: 54, country: 233, lat: 5188, lon: -17666 }, // America/Adak
    Place { zone: 2, country: 71, lat: 903, lon: 3870 }, // Africa/Addis_Ababa
    Place { zone: 348, country: 12, lat: -3492, lon: 13858 }, // Australia/Adelaide
    Place { zone: 236, country: 244, lat: 1275, lon: 4520 }, // Asia/Aden
    Place { zone: 3, country: 3, lat: 3678, lon: 305 }, // Africa/Algiers
    Place { zone: 237, country: 113, lat: 4325, lon: 7695 }, // Asia/Almaty
    Place { zone: 238, country: 112, lat: 3195, lon: 3593 }, // Asia/Amman
    Place { zone: 419, country: 154, lat: 5237, lon: 490 }, // Europe/Amsterdam
    Place { zone: 239, country: 180, lat: 6475, lon: 17748 }, // Asia/Anadyr
    Place { zone: 55, country: 233, lat: 6122, lon: -14990 }, // America/Anchorage
    Place { zone: 420, country: 4, lat: 4250, lon: 152 }, // Europe/Andorra
    Place { zone: 56, country: 6, lat: 1820, lon: -6307 }, // America/Anguilla
    Place { zone: 484, country: 130, lat: -1892, lon: 4752 }, // Indian/Antananarivo
    Place { zone: 57, country: 8, lat: 1705, lon: -6180 }, // America/Antigua
    Place { zone: 498, country: 184, lat: -1383, lon: -17173 }, // Pacific/Apia
    Place { zone: 240, country: 113, lat: 4452, lon: 5027 }, // Asia/Aqtau
    Place { zone: 241, country: 113, lat: 5028, lon: 5717 }, // Asia/Aqtobe
    Place { zone: 58, country: 28, lat: -720, lon: -4820 }, // America/Araguaina
    Place { zone: 72, country: 11, lat: 1250, lon: -6997 }, // America/Aruba
    Place { zone: 242, country: 226, lat: 3795, lon: 5838 }, // Asia/Ashgabat
    Place { zone: 4, country: 68, lat: 1533, lon: 3888 }, // Africa/Asmara
    Place { zone: 421, country: 180, lat: 4635, lon: 4805 }, // Europe/Astrakhan
    Place { zone: 73, country: 171, lat: -2527, lon: -5767 }, // America/Asuncion
    Place { zone: 422, country: 86, lat: 3797, lon: 2372 }, // Europe/Athens
    Place { zone: 74, country: 37, lat: 4876, lon: -9162 }, // America/Atikokan
    Place { zone: 244, country: 113, lat: 4712, lon: 5193 }, // Asia/Atyrau
    Place { zone: 499, country: 156, lat: -3687, lon: 17477 }, // Pacific/Auckland
    Place { zone: 335, country: 176, lat: 3773, lon: -2567 }, // Atlantic/Azores
    Place { zone: 245, country: 104, lat: 3335, lon: 4442 }, // Asia/Baghdad
    Place { zone: 76, country: 28, lat: -1298, lon: -3852 }, // America/Bahia
    Place { zone: 77, country: 141, lat: 2080, lon: -10525 }, // America/Bahia_Banderas
    Place { zone: 246, country: 16, lat: 2638, lon: 5058 }, // Asia/Bahrain
    Place { zone: 247, country: 14, lat: 4038, lon: 4985 }, // Asia/Baku
    Place { zone: 6, country: 134, lat: 1265, lon: -800 }, // Africa/Bamako
    Place { zone: 248, country: 219, lat: 1375, lon: 10052 }, // Asia/Bangkok
    Place { zone: 7, country: 41, lat: 437, lon: 1858 }, // Africa/Bangui
    Place { zone: 8, country: 81, lat: 1347, lon: -1665 }, // Africa/Banjul
    Place { zone: 78, country: 18, lat: 1310, lon: -5962 }, // America/Barbados
    Place { zone: 249, country: 180, lat: 5337, lon: 8375 }, // Asia/Barnaul
    Place { zone: 250, country: 122, lat: 3388, lon: 3550 }, // Asia/Beirut
    Place { zone: 79, country: 28, lat: -145, lon: -4848 }, // America/Belem
    Place { zone: 424, country: 189, lat: 4483, lon: 2050 }, // Europe/Belgrade
    Place { zone: 80, country: 21, lat: 1750, lon: -8820 }, // America/Belize
    Place { zone: 425, country: 83, lat: 5250, lon: 1337 }, // Europe/Berlin
    Place { zone: 336, country: 23, lat: 3228, lon: -6477 }, // Atlantic/Bermuda
    Place { zone: 174, country: 233, lat: 4726, lon: -10178 }, // America/North_Dakota/Beulah
    Place { zone: 251, country: 119, lat: 4290, lon: 7460 }, // Asia/Bishkek
    Place { zone: 9, country: 94, lat: 1185, lon: -1558 }, // Africa/Bissau
    Place { zone: 81, country: 37, lat: 5142, lon: -5712 }, // America/Blanc-Sablon
    Place { zone: 10, country: 131, lat: -1578, lon: 3500 }, // Africa/Blantyre
    Place { zone: 82, country: 28, lat: 282, lon: -6067 }, // America/Boa_Vista
    Place { zone: 83, country: 47, lat: 460, lon: -7408 }, // America/Bogota
    Place { zone: 84, country: 233, lat: 4361, lon: -11620 }, // America/Boise
    Place { zone: 500, country: 170, lat: -622, lon: 15557 }, // Pacific/Bougainville
    Place { zone: 426, country: 193, lat: 4815, lon: 1712 }, // Europe/Bratislava
    Place { zone: 11, country: 50, lat: -427, lon: 1528 }, // Africa/Brazzaville
    Place { zone: 349, country: 12, lat: -2747, lon: 15303 }, // Australia/Brisbane
    Place { zone: 350, country: 12, lat: -3195, lon: 14145 }, // Australia/Broken_Hill
    Place { zone: 252, country: 31, lat: 493, lon: 11492 }, // Asia/Brunei
    Place { zone: 427, country: 20, lat: 5083, lon: 433 }, // Europe/Brussels
    Place { zone: 428, country: 179, lat: 4443, lon: 2610 }, // Europe/Bucharest
    Place { zone: 429, country: 99, lat: 4750, lon: 1908 }, // Europe/Budapest
    Place { zone: 59, country: 9, lat: -3460, lon: -5845 }, // America/Argentina/Buenos_Aires
    Place { zone: 12, country: 34, lat: -338, lon: 2937 }, // Africa/Bujumbura
    Place { zone: 430, country: 83, lat: 4770, lon: 868 }, // Europe/Busingen
    Place { zone: 13, country: 65, lat: 3005, lon: 3125 }, // Africa/Cairo
    Place { zone: 86, country: 37, lat: 6911, lon: -10505 }, // America/Cambridge_Bay
    Place { zone: 87, country: 28, lat: -2045, lon: -5462 }, // America/Campo_Grande
    Place { zone: 337, country: 200, lat: 2810, lon: -1540 }, // Atlantic/Canary
    Place { zone: 88, country: 141, lat: 2108, lon: -8677 }, // America/Cancun
    Place { zone: 338, country: 38, lat: 1492, lon: -2352 }, // Atlantic/Cape_Verde
    Place { zone: 89, country: 238, lat: 1050, lon: -6693 }, // America/Caracas
    Place { zone: 14, country: 148, lat: 3365, lon: -758 }, // Africa/Casablanca
    Place { zone: 223, country: 7, lat: -6628, lon: 11052 }, // Antarctica/Casey
    Place { zone: 60, country: 9, lat: -2847, lon: -6578 }, // America/Argentina/Catamarca
    Place { zone: 91, country: 77, lat: 493, lon: -5233 }, // America/Cayenne
    Place { zone: 92, country: 40, lat: 1930, lon: -8138 }, // America/Cayman
    Place { zone: 175, country: 233, lat: 4712, lon: -10130 }, // America/North_Dakota/Center
    Place { zone: 15, country: 200, lat: 3588, lon: -532 }, // Africa/Ceuta
    Place { zone: 485, country: 30, lat: -733, lon: 7242 }, // Indian/Chagos
    Place { zone: 501, country: 156, lat: -4395, lon: -17655 }, // Pacific/Chatham
    Place { zone: 93, country: 233, lat: 4185, lon: -8765 }, // America/Chicago
    Place { zone: 94, country: 141, lat: 2863, lon: -10608 }, // America/Chihuahua
    Place { zone: 431, country: 143, lat: 4700, lon: 2883 }, // Europe/Chisinau
    Place { zone: 254, country: 180, lat: 5205, lon: 11347 }, // Asia/Chita
    Place { zone: 486, country: 45, lat: -1042, lon: 10572 }, // Indian/Christmas
    Place { zone: 502, country: 142, lat: 742, lon: 15178 }, // Pacific/Chuuk
    Place { zone: 95, country: 141, lat: 3173, lon: -10648 }, // America/Ciudad_Juarez
    Place { zone: 487, country: 46, lat: -1217, lon: 9692 }, // Indian/Cocos
    Place { zone: 258, country: 201, lat: 693, lon: 7985 }, // Asia/Colombo
    Place { zone: 488, country: 48, lat: -1168, lon: 4327 }, // Indian/Comoro
    Place { zone: 16, country: 93, lat: 952, lon: -1372 }, // Africa/Conakry
    Place { zone: 432, country: 59, lat: 5567, lon: 1258 }, // Europe/Copenhagen
    Place { zone: 62, country: 9, lat: -3140, lon: -6418 }, // America/Argentina/Cordoba
    Place { zone: 98, country: 52, lat: 993, lon: -8408 }, // America/Costa_Rica
    Place { zone: 99, country: 43, lat: -4557, lon: -7207 }, // America/Coyhaique
    Place { zone: 100, country: 37, lat: 4910, lon: -11652 }, // America/Creston
    Place { zone: 101, country: 28, lat: -1558, lon: -5608 }, // America/Cuiaba
    Place { zone: 102, country: 55, lat: 1218, lon: -6900 }, // America/Curacao
    Place { zone: 17, country: 188, lat: 1467, lon: -1743 }, // Africa/Dakar
    Place { zone: 260, country: 215, lat: 3350, lon: 3630 }, // Asia/Damascus
    Place { zone: 103, country: 87, lat: 7677, lon: -1867 }, // America/Danmarkshavn
    Place { zone: 18, country: 218, lat: -680, lon: 3928 }, // Africa/Dar_es_Salaam
    Place { zone: 353, country: 12, lat: -1247, lon: 13083 }, // Australia/Darwin
    Place { zone: 224, country: 7, lat: -6858, lon: 7797 }, // Antarctica/Davis
    Place { zone: 104, country: 37, lat: 6407, lon: -13942 }, // America/Dawson
    Place { zone: 105, country: 37, lat: 5577, lon: -12023 }, // America/Dawson_Creek
    Place { zone: 106, country: 233, lat: 3974, lon: -10498 }, // America/Denver
    Place { zone: 107, country: 233, lat: 4233, lon: -8305 }, // America/Detroit
    Place { zone: 261, country: 17, lat: 2372, lon: 9042 }, // Asia/Dhaka
    Place { zone: 262, country: 63, lat: -855, lon: 12558 }, // Asia/Dili
    Place { zone: 19, country: 60, lat: 1160, lon: 4315 }, // Africa/Djibouti
    Place { zone: 108, country: 61, lat: 1530, lon: -6140 }, // America/Dominica
    Place { zone: 20, country: 36, lat: 405, lon: 970 }, // Africa/Douala
    Place { zone: 263, country: 232, lat: 2530, lon: 5530 }, // Asia/Dubai
    Place { zone: 433, country: 105, lat: 5333, lon: -625 }, // Europe/Dublin
    Place { zone: 225, country: 7, lat: -6667, lon: 14002 }, // Antarctica/DumontDUrville
    Place { zone: 264, country: 217, lat: 3858, lon: 6880 }, // Asia/Dushanbe
    Place { zone: 503, country: 43, lat: -2715, lon: -10943 }, // Pacific/Easter
    Place { zone: 109, country: 37, lat: 5355, lon: -11347 }, // America/Edmonton
    Place { zone: 504, country: 236, lat: -1767, lon: 16842 }, // Pacific/Efate
    Place { zone: 110, country: 28, lat: -667, lon: -6987 }, // America/Eirunepe
    Place { zone: 21, country: 243, lat: 2715, lon: -1320 }, // Africa/El_Aaiun
    Place { zone: 111, country: 66, lat: 1370, lon: -8920 }, // America/El_Salvador
    Place { zone: 354, country: 12, lat: -3172, lon: 12887 }, // Australia/Eucla
    Place { zone: 506, country: 221, lat: -937, lon: -17123 }, // Pacific/Fakaofo
    Place { zone: 265, country: 56, lat: 3512, lon: 3395 }, // Asia/Famagusta
    Place { zone: 340, country: 73, lat: 6202, lon: -677 }, // Atlantic/Faroe
    Place { zone: 507, country: 74, lat: -1813, lon: 17842 }, // Pacific/Fiji
    Place { zone: 113, country: 37, lat: 5880, lon: -12270 }, // America/Fort_Nelson
    Place { zone: 115, country: 28, lat: -372, lon: -3850 }, // America/Fortaleza
    Place { zone: 22, country: 191, lat: 850, lon: -1325 }, // Africa/Freetown
    Place { zone: 508, country: 228, lat: -852, lon: 17922 }, // Pacific/Funafuti
    Place { zone: 23, country: 27, lat: -2465, lon: 2592 }, // Africa/Gaborone
    Place { zone: 509, country: 64, lat: -90, lon: -8960 }, // Pacific/Galapagos
    Place { zone: 510, country: 78, lat: -2313, lon: -13495 }, // Pacific/Gambier
    Place { zone: 266, country: 168, lat: 3150, lon: 3447 }, // Asia/Gaza
    Place { zone: 434, country: 85, lat: 3613, lon: -535 }, // Europe/Gibraltar
    Place { zone: 116, country: 37, lat: 4620, lon: -5995 }, // America/Glace_Bay
    Place { zone: 118, country: 37, lat: 5333, lon: -6042 }, // America/Goose_Bay
    Place { zone: 119, country: 227, lat: 2147, lon: -7113 }, // America/Grand_Turk
    Place { zone: 120, country: 88, lat: 1205, lon: -6175 }, // America/Grenada
    Place { zone: 511, country: 195, lat: -953, lon: 16020 }, // Pacific/Guadalcanal
    Place { zone: 121, country: 89, lat: 1623, lon: -6153 }, // America/Guadeloupe
    Place { zone: 512, country: 90, lat: 1347, lon: 14475 }, // Pacific/Guam
    Place { zone: 122, country: 91, lat: 1463, lon: -9052 }, // America/Guatemala
    Place { zone: 123, country: 64, lat: -217, lon: -7983 }, // America/Guayaquil
    Place { zone: 435, country: 92, lat: 4945, lon: -254 }, // Europe/Guernsey
    Place { zone: 124, country: 95, lat: 680, lon: -5817 }, // America/Guyana
    Place { zone: 125, country: 37, lat: 4465, lon: -6360 }, // America/Halifax
    Place { zone: 24, country: 246, lat: -1783, lon: 3105 }, // Africa/Harare
    Place { zone: 126, country: 54, lat: 2313, lon: -8237 }, // America/Havana
    Place { zone: 268, country: 168, lat: 3153, lon: 3510 }, // Asia/Hebron
    Place { zone: 436, country: 75, lat: 6017, lon: 2497 }, // Europe/Helsinki
    Place { zone: 127, country: 141, lat: 2907, lon: -11097 }, // America/Hermosillo
    Place { zone: 269, country: 239, lat: 1075, lon: 10667 }, // Asia/Ho_Chi_Minh
    Place { zone: 355, country: 12, lat: -4288, lon: 14732 }, // Australia/Hobart
    Place { zone: 270, country: 98, lat: 2228, lon: 11415 }, // Asia/Hong_Kong
    Place { zone: 513, country: 233, lat: 2131, lon: -15786 }, // Pacific/Honolulu
    Place { zone: 271, country: 145, lat: 4802, lon: 9165 }, // Asia/Hovd
    Place { zone: 128, country: 233, lat: 3977, lon: -8616 }, // America/Indiana/Indianapolis
    Place { zone: 137, country: 37, lat: 6835, lon: -13372 }, // America/Inuvik
    Place { zone: 138, country: 37, lat: 6373, lon: -6847 }, // America/Iqaluit
    Place { zone: 272, country: 180, lat: 5227, lon: 10433 }, // Asia/Irkutsk
    Place { zone: 437, country: 106, lat: 5415, lon: -447 }, // Europe/Isle_of_Man
    Place { zone: 438, country: 225, lat: 4102, lon: 2897 }, // Europe/Istanbul
    Place { zone: 274, country: 102, lat: -617, lon: 10680 }, // Asia/Jakarta
    Place { zone: 139, country: 109, lat: 1797, lon: -7679 }, // America/Jamaica
    Place { zone: 275, country: 102, lat: -253, lon: 14070 }, // Asia/Jayapura
    Place { zone: 439, country: 111, lat: 4918, lon: -211 }, // Europe/Jersey
    Place { zone: 276, country: 107, lat: 3178, lon: 3522 }, // Asia/Jerusalem
    Place { zone: 25, country: 197, lat: -2625, lon: 2800 }, // Africa/Johannesburg
    Place { zone: 26, country: 199, lat: 485, lon: 3162 }, // Africa/Juba
    Place { zone: 63, country: 9, lat: -2418, lon: -6530 }, // America/Argentina/Jujuy
    Place { zone: 141, country: 233, lat: 5830, lon: -13442 }, // America/Juneau
    Place { zone: 277, country: 1, lat: 3452, lon: 6920 }, // Asia/Kabul
    Place { zone: 440, country: 180, lat: 5472, lon: 2050 }, // Europe/Kaliningrad
    Place { zone: 278, country: 180, lat: 5302, lon: 15865 }, // Asia/Kamchatka
    Place { zone: 27, country: 230, lat: 32, lon: 3242 }, // Africa/Kampala
    Place { zone: 515, country: 115, lat: -278, lon: -17172 }, // Pacific/Kanton
    Place { zone: 279, country: 166, lat: 2487, lon: 6705 }, // Asia/Karachi
    Place { zone: 281, country: 153, lat: 2772, lon: 8532 }, // Asia/Kathmandu
    Place { zone: 489, country: 79, lat: -4935, lon: 7022 }, // Indian/Kerguelen
    Place { zone: 283, country: 180, lat: 6266, lon: 13555 }, // Asia/Khandyga
    Place { zone: 28, country: 210, lat: 1560, lon: 3253 }, // Africa/Khartoum
    Place { zone: 29, country: 181, lat: -195, lon: 3007 }, // Africa/Kigali
    Place { zone: 30, country: 49, lat: -430, lon: 1530 }, // Africa/Kinshasa
    Place { zone: 516, country: 115, lat: 187, lon: -15733 }, // Pacific/Kiritimati
    Place { zone: 442, country: 180, lat: 5860, lon: 4965 }, // Europe/Kirov
    Place { zone: 129, country: 233, lat: 4130, lon: -8662 }, // America/Indiana/Knox
    Place { zone: 284, country: 101, lat: 2253, lon: 8837 }, // Asia/Kolkata
    Place { zone: 517, country: 142, lat: 532, lon: 16298 }, // Pacific/Kosrae
    Place { zone: 145, country: 39, lat: 1215, lon: -6828 }, // America/Kralendijk
    Place { zone: 285, country: 180, lat: 5602, lon: 9283 }, // Asia/Krasnoyarsk
    Place { zone: 286, country: 132, lat: 317, lon: 10170 }, // Asia/Kuala_Lumpur
    Place { zone: 287, country: 132, lat: 155, lon: 11033 }, // Asia/Kuching
    Place { zone: 288, country: 118, lat: 2933, lon: 4798 }, // Asia/Kuwait
    Place { zone: 518, country: 136, lat: 908, lon: 16733 }, // Pacific/Kwajalein
    Place { zone: 443, country: 231, lat: 5043, lon: 3052 }, // Europe/Kyiv
    Place { zone: 146, country: 25, lat: -1650, lon: -6815 }, // America/La_Paz
    Place { zone: 64, country: 9, lat: -2943, lon: -6685 }, // America/Argentina/La_Rioja
    Place { zone: 31, country: 159, lat: 645, lon: 340 }, // Africa/Lagos
    Place { zone: 32, country: 80, lat: 38, lon: 945 }, // Africa/Libreville
    Place { zone: 147, country: 172, lat: -1205, lon: -7705 }, // America/Lima
    Place { zone: 357, country: 12, lat: -2027, lon: 14900 }, // Australia/Lindeman
    Place { zone: 444, country: 176, lat: 3872, lon: -913 }, // Europe/Lisbon
    Place { zone: 445, country: 194, lat: 4605, lon: 1452 }, // Europe/Ljubljana
    Place { zone: 33, country: 220, lat: 613, lon: 122 }, // Africa/Lome
    Place { zone: 446, country: 29, lat: 5151, lon: -13 }, // Europe/London
    Place { zone: 235, country: 212, lat: 7800, lon: 1600 }, // Arctic/Longyearbyen
    Place { zone: 358, country: 12, lat: -3155, lon: 15908 }, // Australia/Lord_Howe
    Place { zone: 148, country: 233, lat: 3405, lon: -11824 }, // America/Los_Angeles
    Place { zone: 142, country: 233, lat: 3825, lon: -8576 }, // America/Kentucky/Louisville
    Place { zone: 150, country: 206, lat: 1805, lon: -6305 }, // America/Lower_Princes
    Place { zone: 34, country: 5, lat: -880, lon: 1323 }, // Africa/Luanda
    Place { zone: 35, country: 49, lat: -1167, lon: 2747 }, // Africa/Lubumbashi
    Place { zone: 36, country: 245, lat: -1542, lon: 2828 }, // Africa/Lusaka
    Place { zone: 447, country: 128, lat: 4960, lon: 615 }, // Europe/Luxembourg
    Place { zone: 290, country: 129, lat: 2220, lon: 11354 }, // Asia/Macau
    Place { zone: 151, country: 28, lat: -967, lon: -3572 }, // America/Maceio
    Place { zone: 226, country: 12, lat: -5450, lon: 15895 }, // Antarctica/Macquarie
    Place { zone: 342, country: 176, lat: 3263, lon: -1690 }, // Atlantic/Madeira
    Place { zone: 448, country: 200, lat: 4040, lon: -368 }, // Europe/Madrid
    Place { zone: 291, country: 180, lat: 5957, lon: 15080 }, // Asia/Magadan
    Place { zone: 490, country: 190, lat: -467, lon: 5547 }, // Indian/Mahe
    Place { zone: 519, country: 136, lat: 715, lon: 17120 }, // Pacific/Majuro
    Place { zone: 292, country: 102, lat: -512, lon: 11940 }, // Asia/Makassar
    Place { zone: 37, country: 67, lat: 375, lon: 878 }, // Africa/Malabo
    Place { zone: 491, country: 133, lat: 417, lon: 7350 }, // Indian/Maldives
    Place { zone: 449, country: 135, lat: 3590, lon: 1452 }, // Europe/Malta
    Place { zone: 152, country: 157, lat: 1215, lon: -8628 }, // America/Managua
    Place { zone: 153, country: 28, lat: -313, lon: -6002 }, // America/Manaus
    Place { zone: 293, country: 173, lat: 1459, lon: 12097 }, // Asia/Manila
    Place { zone: 38, country: 149, lat: -2597, lon: 3258 }, // Africa/Maputo
    Place { zone: 130, country: 233, lat: 3838, lon: -8634 }, // America/Indiana/Marengo
    Place { zone: 450, country: 247, lat: 6010, lon: 1995 }, // Europe/Mariehamn
    Place { zone: 154, country: 207, lat: 1807, lon: -6308 }, // America/Marigot
    Place { zone: 520, country: 78, lat: -900, lon: -13950 }, // Pacific/Marquesas
    Place { zone: 155, country: 137, lat: 1460, lon: -6108 }, // America/Martinique
    Place { zone: 39, country: 123, lat: -2947, lon: 2750 }, // Africa/Maseru
    Place { zone: 156, country: 141, lat: 2583, lon: -9750 }, // America/Matamoros
    Place { zone: 492, country: 139, lat: -2017, lon: 5750 }, // Indian/Mauritius
    Place { zone: 227, country: 7, lat: -6760, lon: 6288 }, // Antarctica/Mawson
    Place { zone: 493, country: 140, lat: -1278, lon: 4523 }, // Indian/Mayotte
    Place { zone: 157, country: 141, lat: 2322, lon: -10642 }, // America/Mazatlan
    Place { zone: 40, country: 70, lat: -2630, lon: 3110 }, // Africa/Mbabane
    Place { zone: 228, country: 7, lat: -7783, lon: 16660 }, // Antarctica/McMurdo
    Place { zone: 359, country: 12, lat: -3782, lon: 14497 }, // Australia/Melbourne
    Place { zone: 65, country: 9, lat: -3288, lon: -6882 }, // America/Argentina/Mendoza
    Place { zone: 159, country: 233, lat: 4511, lon: -8761 }, // America/Menominee
    Place { zone: 160, country: 141, lat: 2097, lon: -8962 }, // America/Merida
    Place { zone: 161, country: 233, lat: 5513, lon: -13158 }, // America/Metlakatla
    Place { zone: 162, country: 141, lat: 1940, lon: -9915 }, // America/Mexico_City
    Place { zone: 521, country: 229, lat: 2822, lon: -17737 }, // Pacific/Midway
    Place { zone: 451, country: 19, lat: 5390, lon: 2757 }, // Europe/Minsk
    Place { zone: 163, country: 208, lat: 4705, lon: -5633 }, // America/Miquelon
    Place { zone: 41, country: 196, lat: 207, lon: 4537 }, // Africa/Mogadishu
    Place { zone: 452, country: 144, lat: 4370, lon: 738 }, // Europe/Monaco
    Place { zone: 164, country: 37, lat: 4610, lon: -6478 }, // America/Moncton
    Place { zone: 42, country: 124, lat: 630, lon: -1078 }, // Africa/Monrovia
    Place { zone: 165, country: 141, lat: 2567, lon: -10032 }, // America/Monterrey
    Place { zone: 166, country: 234, lat: -3491, lon: -5621 }, // America/Montevideo
    Place { zone: 143, country: 233, lat: 3683, lon: -8485 }, // America/Kentucky/Monticello
    Place { zone: 168, country: 147, lat: 1672, lon: -6222 }, // America/Montserrat
    Place { zone: 453, country: 180, lat: 5576, lon: 3762 }, // Europe/Moscow
    Place { zone: 294, country: 165, lat: 2360, lon: 5858 }, // Asia/Muscat
    Place { zone: 43, country: 114, lat: -128, lon: 3682 }, // Africa/Nairobi
    Place { zone: 169, country: 15, lat: 2508, lon: -7735 }, // America/Nassau
    Place { zone: 522, country: 152, lat: -52, lon: 16692 }, // Pacific/Nauru
    Place { zone: 44, country: 42, lat: 1212, lon: 1505 }, // Africa/Ndjamena
    Place { zone: 176, country: 233, lat: 4685, lon: -10141 }, // America/North_Dakota/New_Salem
    Place { zone: 170, country: 233, lat: 4071, lon: -7401 }, // America/New_York
    Place { zone: 45, country: 158, lat: 1352, lon: 212 }, // Africa/Niamey
    Place { zone: 295, country: 56, lat: 3517, lon: 3337 }, // Asia/Nicosia
    Place { zone: 523, country: 160, lat: -1902, lon: -16992 }, // Pacific/Niue
    Place { zone: 172, country: 233, lat: 6450, lon: -16541 }, // America/Nome
    Place { zone: 524, country: 161, lat: -2905, lon: 16797 }, // Pacific/Norfolk
    Place { zone: 173, country: 28, lat: -385, lon: -3242 }, // America/Noronha
    Place { zone: 46, country: 138, lat: 1810, lon: -1595 }, // Africa/Nouakchott
    Place { zone: 525, country: 155, lat: -2227, lon: 16645 }, // Pacific/Noumea
    Place { zone: 296, country: 180, lat: 5375, lon: 8712 }, // Asia/Novokuznetsk
    Place { zone: 297, country: 180, lat: 5503, lon: 8292 }, // Asia/Novosibirsk
    Place { zone: 177, country: 87, lat: 6418, lon: -5173 }, // America/Nuuk
    Place { zone: 178, country: 141, lat: 2957, lon: -10442 }, // America/Ojinaga
    Place { zone: 298, country: 180, lat: 5500, lon: 7340 }, // Asia/Omsk
    Place { zone: 299, country: 113, lat: 5122, lon: 5135 }, // Asia/Oral
    Place { zone: 455, country: 164, lat: 5992, lon: 1075 }, // Europe/Oslo
    Place { zone: 47, country: 33, lat: 1237, lon: -152 }, // Africa/Ouagadougou
    Place { zone: 526, country: 183, lat: -1427, lon: -17070 }, // Pacific/Pago_Pago
    Place { zone: 527, country: 167, lat: 733, lon: 13448 }, // Pacific/Palau
    Place { zone: 229, country: 7, lat: -6480, lon: -6410 }, // Antarctica/Palmer
    Place { zone: 179, country: 169, lat: 897, lon: -7953 }, // America/Panama
    Place { zone: 181, country: 211, lat: 583, lon: -5517 }, // America/Paramaribo
    Place { zone: 456, country: 76, lat: 4887, lon: 233 }, // Europe/Paris
    Place { zone: 362, country: 12, lat: -3195, lon: 11585 }, // Australia/Perth
    Place { zone: 131, country: 233, lat: 3849, lon: -8728 }, // America/Indiana/Petersburg
    Place { zone: 300, country: 35, lat: 1155, lon: 10492 }, // Asia/Phnom_Penh
    Place { zone: 182, country: 233, lat: 3345, lon: -11207 }, // America/Phoenix
    Place { zone: 528, country: 174, lat: -2507, lon: -13008 }, // Pacific/Pitcairn
    Place { zone: 457, country: 146, lat: 4243, lon: 1927 }, // Europe/Podgorica
    Place { zone: 529, country: 142, lat: 697, lon: 15822 }, // Pacific/Pohnpei
    Place { zone: 301, country: 102, lat: -3, lon: 10933 }, // Asia/Pontianak
    Place { zone: 183, country: 96, lat: 1853, lon: -7233 }, // America/Port-au-Prince
    Place { zone: 531, country: 170, lat: -950, lon: 14717 }, // Pacific/Port_Moresby
    Place { zone: 184, country: 223, lat: 1065, lon: -6152 }, // America/Port_of_Spain
    Place { zone: 48, country: 22, lat: 648, lon: 262 }, // Africa/Porto-Novo
    Place { zone: 186, country: 28, lat: -877, lon: -6390 }, // America/Porto_Velho
    Place { zone: 458, country: 57, lat: 5008, lon: 1443 }, // Europe/Prague
    Place { zone: 187, country: 177, lat: 1847, lon: -6611 }, // America/Puerto_Rico
    Place { zone: 188, country: 43, lat: -5315, lon: -7092 }, // America/Punta_Arenas
    Place { zone: 302, country: 116, lat: 3902, lon: 12575 }, // Asia/Pyongyang
    Place { zone: 303, country: 178, lat: 2528, lon: 5153 }, // Asia/Qatar
    Place { zone: 304, country: 113, lat: 5320, lon: 6362 }, // Asia/Qostanay
    Place { zone: 305, country: 113, lat: 4480, lon: 6547 }, // Asia/Qyzylorda
    Place { zone: 190, country: 37, lat: 6282, lon: -9208 }, // America/Rankin_Inlet
    Place { zone: 532, country: 51, lat: -2123, lon: -15977 }, // Pacific/Rarotonga
    Place { zone: 191, country: 28, lat: -805, lon: -3490 }, // America/Recife
    Place { zone: 192, country: 37, lat: 5040, lon: -10465 }, // America/Regina
    Place { zone: 193, country: 37, lat: 7470, lon: -9483 }, // America/Resolute
    Place { zone: 494, country: 182, lat: -2087, lon: 5547 }, // Indian/Reunion
    Place { zone: 343, country: 100, lat: 6415, lon: -2185 }, // Atlantic/Reykjavik
    Place { zone: 459, country: 121, lat: 5695, lon: 2410 }, // Europe/Riga
    Place { zone: 194, country: 28, lat: -997, lon: -6780 }, // America/Rio_Branco
    Place { zone: 66, country: 9, lat: -5163, lon: -6922 }, // America/Argentina/Rio_Gallegos
    Place { zone: 307, country: 187, lat: 2463, lon: 4672 }, // Asia/Riyadh
    Place { zone: 460, country: 108, lat: 4190, lon: 1248 }, // Europe/Rome
    Place { zone: 230, country: 7, lat: -6757, lon: -6813 }, // Antarctica/Rothera
    Place { zone: 533, country: 163, lat: 1520, lon: 14575 }, // Pacific/Saipan
    Place { zone: 309, country: 180, lat: 4697, lon: 14270 }, // Asia/Sakhalin
    Place { zone: 67, country: 9, lat: -2478, lon: -6542 }, // America/Argentina/Salta
    Place { zone: 461, country: 180, lat: 5320, lon: 5015 }, // Europe/Samara
    Place { zone: 310, country: 235, lat: 3967, lon: 6680 }, // Asia/Samarkand
    Place { zone: 68, country: 9, lat: -3153, lon: -6852 }, // America/Argentina/San_Juan
    Place { zone: 69, country: 9, lat: -3332, lon: -6635 }, // America/Argentina/San_Luis
    Place { zone: 462, country: 185, lat: 4392, lon: 1247 }, // Europe/San_Marino
    Place { zone: 197, country: 28, lat: -243, lon: -5487 }, // America/Santarem
    Place { zone: 198, country: 43, lat: -3345, lon: -7067 }, // America/Santiago
    Place { zone: 199, country: 62, lat: 1847, lon: -6990 }, // America/Santo_Domingo
    Place { zone: 200, country: 28, lat: -2353, lon: -4662 }, // America/Sao_Paulo
    Place { zone: 49, country: 186, lat: 33, lon: 673 }, // Africa/Sao_Tome
    Place { zone: 463, country: 26, lat: 4387, lon: 1842 }, // Europe/Sarajevo
    Place { zone: 464, country: 180, lat: 5157, lon: 4603 }, // Europe/Saratov
    Place { zone: 201, country: 87, lat: 7048, lon: -2197 }, // America/Scoresbysund
    Place { zone: 311, country: 117, lat: 3755, lon: 12697 }, // Asia/Seoul
    Place { zone: 312, country: 44, lat: 3123, lon: 12147 }, // Asia/Shanghai
    Place { zone: 465, country: 231, lat: 4495, lon: 3410 }, // Europe/Simferopol
    Place { zone: 313, country: 192, lat: 128, lon: 10385 }, // Asia/Singapore
    Place { zone: 203, country: 233, lat: 5718, lon: -13530 }, // America/Sitka
    Place { zone: 466, country: 162, lat: 4198, lon: 2143 }, // Europe/Skopje
    Place { zone: 467, country: 32, lat: 4268, lon: 2332 }, // Europe/Sofia
    Place { zone: 344, country: 198, lat: -5427, lon: -3653 }, // Atlantic/South_Georgia
    Place { zone: 314, country: 180, lat: 6747, lon: 15372 }, // Asia/Srednekolymsk
    Place { zone: 204, country: 202, lat: 1788, lon: -6285 }, // America/St_Barthelemy
    Place { zone: 345, country: 203, lat: -1592, lon: -570 }, // Atlantic/St_Helena
    Place { zone: 205, country: 37, lat: 4757, lon: -5272 }, // America/St_Johns
    Place { zone: 206, country: 204, lat: 1730, lon: -6272 }, // America/St_Kitts
    Place { zone: 207, country: 205, lat: 1402, lon: -6100 }, // America/St_Lucia
    Place { zone: 208, country: 241, lat: 1835, lon: -6493 }, // America/St_Thomas
    Place { zone: 209, country: 209, lat: 1315, lon: -6123 }, // America/St_Vincent
    Place { zone: 346, country: 72, lat: -5170, lon: -5785 }, // Atlantic/Stanley
    Place { zone: 468, country: 213, lat: 5933, lon: 1805 }, // Europe/Stockholm
    Place { zone: 210, country: 37, lat: 5028, lon: -10783 }, // America/Swift_Current
    Place { zone: 365, country: 12, lat: -3387, lon: 15122 }, // Australia/Sydney
    Place { zone: 232, country: 7, lat: -6901, lon: 3959 }, // Antarctica/Syowa
    Place { zone: 535, country: 78, lat: -1753, lon: -14957 }, // Pacific/Tahiti
    Place { zone: 315, country: 216, lat: 2505, lon: 12150 }, // Asia/Taipei
    Place { zone: 469, country: 69, lat: 5942, lon: 2475 }, // Europe/Tallinn
    Place { zone: 536, country: 115, lat: 142, lon: 17300 }, // Pacific/Tarawa
    Place { zone: 316, country: 235, lat: 4133, lon: 6930 }, // Asia/Tashkent
    Place { zone: 317, country: 82, lat: 4172, lon: 4482 }, // Asia/Tbilisi
    Place { zone: 211, country: 97, lat: 1410, lon: -8722 }, // America/Tegucigalpa
    Place { zone: 318, country: 103, lat: 3567, lon: 5143 }, // Asia/Tehran
    Place { zone: 132, country: 233, lat: 3795, lon: -8676 }, // America/Indiana/Tell_City
    Place { zone: 321, country: 24, lat: 2747, lon: 8965 }, // Asia/Thimphu
    Place { zone: 212, country: 87, lat: 7657, lon: -6878 }, // America/Thule
    Place { zone: 214, country: 141, lat: 3253, lon: -11702 }, // America/Tijuana
    Place { zone: 470, country: 2, lat: 4133, lon: 1983 }, // Europe/Tirane
    Place { zone: 322, country: 110, lat: 3565, lon: 13974 }, // Asia/Tokyo
    Place { zone: 323, country: 180, lat: 5650, lon: 8497 }, // Asia/Tomsk
    Place { zone: 537, country: 222, lat: -2113, lon: -17520 }, // Pacific/Tongatapu
    Place { zone: 215, country: 37, lat: 4365, lon: -7938 }, // America/Toronto
    Place { zone: 216, country: 240, lat: 1845, lon: -6462 }, // America/Tortola
    Place { zone: 51, country: 125, lat: 3290, lon: 1318 }, // Africa/Tripoli
    Place { zone: 233, country: 7, lat: -7201, lon: 254 }, // Antarctica/Troll
    Place { zone: 70, country: 9, lat: -2682, lon: -6522 }, // America/Argentina/Tucuman
    Place { zone: 52, country: 224, lat: 3680, lon: 1018 }, // Africa/Tunis
    Place { zone: 325, country: 145, lat: 4792, lon: 10688 }, // Asia/Ulaanbaatar
    Place { zone: 472, country: 180, lat: 5433, lon: 4840 }, // Europe/Ulyanovsk
    Place { zone: 327, country: 44, lat: 4380, lon: 8758 }, // Asia/Urumqi
    Place { zone: 71, country: 9, lat: -5480, lon: -6830 }, // America/Argentina/Ushuaia
    Place { zone: 328, country: 180, lat: 6456, lon: 14323 }, // Asia/Ust-Nera
    Place { zone: 554, country: 0, lat: -32768, lon: 0 }, // UTC
    Place { zone: 474, country: 126, lat: 4715, lon: 952 }, // Europe/Vaduz
    Place { zone: 217, country: 37, lat: 4927, lon: -12312 }, // America/Vancouver
    Place { zone: 475, country: 237, lat: 4190, lon: 1245 }, // Europe/Vatican
    Place { zone: 133, country: 233, lat: 3875, lon: -8507 }, // America/Indiana/Vevay
    Place { zone: 476, country: 13, lat: 4822, lon: 1633 }, // Europe/Vienna
    Place { zone: 329, country: 120, lat: 1797, lon: 10260 }, // Asia/Vientiane
    Place { zone: 477, country: 127, lat: 5468, lon: 2532 }, // Europe/Vilnius
    Place { zone: 134, country: 233, lat: 3868, lon: -8753 }, // America/Indiana/Vincennes
    Place { zone: 330, country: 180, lat: 4317, lon: 13193 }, // Asia/Vladivostok
    Place { zone: 478, country: 180, lat: 4873, lon: 4442 }, // Europe/Volgograd
    Place { zone: 234, country: 7, lat: -7840, lon: 10690 }, // Antarctica/Vostok
    Place { zone: 539, country: 229, lat: 1928, lon: 16662 }, // Pacific/Wake
    Place { zone: 540, country: 242, lat: -1330, lon: -17617 }, // Pacific/Wallis
    Place { zone: 479, country: 175, lat: 5225, lon: 2100 }, // Europe/Warsaw
    Place { zone: 219, country: 37, lat: 6072, lon: -13505 }, // America/Whitehorse
    Place { zone: 135, country: 233, lat: 4105, lon: -8660 }, // America/Indiana/Winamac
    Place { zone: 53, country: 151, lat: -2257, lon: 1710 }, // Africa/Windhoek
    Place { zone: 220, country: 37, lat: 4988, lon: -9715 }, // America/Winnipeg
    Place { zone: 221, country: 233, lat: 5955, lon: -13973 }, // America/Yakutat
    Place { zone: 331, country: 180, lat: 6200, lon: 12967 }, // Asia/Yakutsk
    Place { zone: 332, country: 150, lat: 1678, lon: 9617 }, // Asia/Yangon
    Place { zone: 333, country: 180, lat: 5685, lon: 6060 }, // Asia/Yekaterinburg
    Place { zone: 334, country: 10, lat: 4018, lon: 4450 }, // Asia/Yerevan
    Place { zone: 480, country: 53, lat: 4580, lon: 1597 }, // Europe/Zagreb
    Place { zone: 482, country: 214, lat: 4738, lon: 853 }, // Europe/Zurich
];

/// One in each line, by their numbers. The first is none.
pub static COUNTRIES: &str = "\
\n\
Afghanistan\n\
Albania\n\
Algeria\n\
Andorra\n\
Angola\n\
Anguilla\n\
Antarctica\n\
Antigua & Barbuda\n\
Argentina\n\
Armenia\n\
Aruba\n\
Australia\n\
Austria\n\
Azerbaijan\n\
Bahamas\n\
Bahrain\n\
Bangladesh\n\
Barbados\n\
Belarus\n\
Belgium\n\
Belize\n\
Benin\n\
Bermuda\n\
Bhutan\n\
Bolivia\n\
Bosnia & Herzegovina\n\
Botswana\n\
Brazil\n\
Britain (UK)\n\
British Indian Ocean Territory\n\
Brunei\n\
Bulgaria\n\
Burkina Faso\n\
Burundi\n\
Cambodia\n\
Cameroon\n\
Canada\n\
Cape Verde\n\
Caribbean NL\n\
Cayman Islands\n\
Central African Rep.\n\
Chad\n\
Chile\n\
China\n\
Christmas Island\n\
Cocos (Keeling) Islands\n\
Colombia\n\
Comoros\n\
Congo (Dem. Rep.)\n\
Congo (Rep.)\n\
Cook Islands\n\
Costa Rica\n\
Croatia\n\
Cuba\n\
Curaçao\n\
Cyprus\n\
Czech Republic\n\
Côte d’Ivoire\n\
Denmark\n\
Djibouti\n\
Dominica\n\
Dominican Republic\n\
East Timor\n\
Ecuador\n\
Egypt\n\
El Salvador\n\
Equatorial Guinea\n\
Eritrea\n\
Estonia\n\
Eswatini (Swaziland)\n\
Ethiopia\n\
Falkland Islands\n\
Faroe Islands\n\
Fiji\n\
Finland\n\
France\n\
French Guiana\n\
French Polynesia\n\
French S. Terr.\n\
Gabon\n\
Gambia\n\
Georgia\n\
Germany\n\
Ghana\n\
Gibraltar\n\
Greece\n\
Greenland\n\
Grenada\n\
Guadeloupe\n\
Guam\n\
Guatemala\n\
Guernsey\n\
Guinea\n\
Guinea-Bissau\n\
Guyana\n\
Haiti\n\
Honduras\n\
Hong Kong\n\
Hungary\n\
Iceland\n\
India\n\
Indonesia\n\
Iran\n\
Iraq\n\
Ireland\n\
Isle of Man\n\
Israel\n\
Italy\n\
Jamaica\n\
Japan\n\
Jersey\n\
Jordan\n\
Kazakhstan\n\
Kenya\n\
Kiribati\n\
Korea (North)\n\
Korea (South)\n\
Kuwait\n\
Kyrgyzstan\n\
Laos\n\
Latvia\n\
Lebanon\n\
Lesotho\n\
Liberia\n\
Libya\n\
Liechtenstein\n\
Lithuania\n\
Luxembourg\n\
Macau\n\
Madagascar\n\
Malawi\n\
Malaysia\n\
Maldives\n\
Mali\n\
Malta\n\
Marshall Islands\n\
Martinique\n\
Mauritania\n\
Mauritius\n\
Mayotte\n\
Mexico\n\
Micronesia\n\
Moldova\n\
Monaco\n\
Mongolia\n\
Montenegro\n\
Montserrat\n\
Morocco\n\
Mozambique\n\
Myanmar (Burma)\n\
Namibia\n\
Nauru\n\
Nepal\n\
Netherlands\n\
New Caledonia\n\
New Zealand\n\
Nicaragua\n\
Niger\n\
Nigeria\n\
Niue\n\
Norfolk Island\n\
North Macedonia\n\
Northern Mariana Islands\n\
Norway\n\
Oman\n\
Pakistan\n\
Palau\n\
Palestine\n\
Panama\n\
Papua New Guinea\n\
Paraguay\n\
Peru\n\
Philippines\n\
Pitcairn\n\
Poland\n\
Portugal\n\
Puerto Rico\n\
Qatar\n\
Romania\n\
Russia\n\
Rwanda\n\
Réunion\n\
Samoa (American)\n\
Samoa (western)\n\
San Marino\n\
Sao Tome & Principe\n\
Saudi Arabia\n\
Senegal\n\
Serbia\n\
Seychelles\n\
Sierra Leone\n\
Singapore\n\
Slovakia\n\
Slovenia\n\
Solomon Islands\n\
Somalia\n\
South Africa\n\
South Georgia & the South Sandwich Islands\n\
South Sudan\n\
Spain\n\
Sri Lanka\n\
St Barthelemy\n\
St Helena\n\
St Kitts & Nevis\n\
St Lucia\n\
St Maarten (Dutch)\n\
St Martin (French)\n\
St Pierre & Miquelon\n\
St Vincent\n\
Sudan\n\
Suriname\n\
Svalbard & Jan Mayen\n\
Sweden\n\
Switzerland\n\
Syria\n\
Taiwan\n\
Tajikistan\n\
Tanzania\n\
Thailand\n\
Togo\n\
Tokelau\n\
Tonga\n\
Trinidad & Tobago\n\
Tunisia\n\
Turkey\n\
Turkmenistan\n\
Turks & Caicos Is\n\
Tuvalu\n\
US minor outlying islands\n\
Uganda\n\
Ukraine\n\
United Arab Emirates\n\
United States\n\
Uruguay\n\
Uzbekistan\n\
Vanuatu\n\
Vatican City\n\
Venezuela\n\
Vietnam\n\
Virgin Islands (UK)\n\
Virgin Islands (US)\n\
Wallis & Futuna\n\
Western Sahara\n\
Yemen\n\
Zambia\n\
Zimbabwe\n\
Åland Islands\n\
";

/// The usual zones of the countries that have several, by their places.
#[rustfmt::skip]
pub static COMMON: &[u16] = &[
    273, 83, 109, 213, 299, 11, 160, // US
    382, 395, 121, 411, 319, 151, 356, // CA
    254, 262, 377, 156, 71, // MX
    340, 31, 132, 318, 233, // BR
    64, 95, // AR
    338, // CL
    148, // EC
    284, // GL
    224, // ES
    207, // PT
    275, // CY
    266, 178, 332, 415, 286, 283, 195, 165, 402, // RU
    7, // KZ
    370, // UZ
    388, // MN
    168, 228, 170, // ID
    364, 249, 58, 296, 4, 158, 105, // AU
    28, // NZ
    305, // PG
];

/// Big cities without a zone of their own, one in each line.
pub static CITIES: &str = "\
Aarhus\n\
Abu Dhabi\n\
Abuja\n\
Ahmedabad\n\
Albuquerque\n\
Aleppo\n\
Alexandria\n\
Ankara\n\
Antalya\n\
Antwerp\n\
Arequipa\n\
Astana\n\
Atlanta\n\
Austin\n\
Bali\n\
Baltimore\n\
Bandung\n\
Bangalore\n\
Barcelona\n\
Barranquilla\n\
Basel\n\
Basra\n\
Beijing\n\
Belfast\n\
Belo Horizonte\n\
Bengaluru\n\
Bergen\n\
Bern\n\
Bilbao\n\
Birmingham\n\
Bologna\n\
Bordeaux\n\
Boston\n\
Brasilia\n\
Bremen\n\
Bristol\n\
Brno\n\
Buffalo\n\
Bursa\n\
Busan\n\
Cairns\n\
Calgary\n\
Cali\n\
Canberra\n\
Cape Town\n\
Cardiff\n\
Cartagena\n\
Cebu\n\
Charlotte\n\
Chelyabinsk\n\
Chengdu\n\
Chennai\n\
Chiang Mai\n\
Chittagong\n\
Chongqing\n\
Christchurch\n\
Cincinnati\n\
Cleveland\n\
Cluj\n\
Cologne\n\
Colorado Springs\n\
Columbus\n\
Concepcion\n\
Cork\n\
Curitiba\n\
Cusco\n\
Da Nang\n\
Dallas\n\
Davao\n\
Delhi\n\
Denpasar\n\
Dnipro\n\
Dodoma\n\
Dresden\n\
Dunedin\n\
Durban\n\
Dusseldorf\n\
Edinburgh\n\
Eindhoven\n\
El Paso\n\
Erbil\n\
Fez\n\
Florence\n\
Florianopolis\n\
Fort Worth\n\
Frankfurt\n\
Fukuoka\n\
Galway\n\
Gdansk\n\
Geneva\n\
Genoa\n\
Ghent\n\
Giza\n\
Glasgow\n\
Goiania\n\
Gold Coast\n\
Gothenburg\n\
Graz\n\
Guadalajara\n\
Guangzhou\n\
Haifa\n\
Hamburg\n\
Hamilton\n\
Hangzhou\n\
Hanoi\n\
Hanover\n\
Harbin\n\
Hiroshima\n\
Houston\n\
Hyderabad\n\
Ibadan\n\
Incheon\n\
Innsbruck\n\
Isfahan\n\
Islamabad\n\
Izmir\n\
Jacksonville\n\
Jaipur\n\
Jeddah\n\
Johor Bahru\n\
Kano\n\
Kansas City\n\
Kaohsiung\n\
Kazan\n\
Kharkiv\n\
Kobe\n\
Kochi\n\
Krakow\n\
Kumasi\n\
Kyoto\n\
La Plata\n\
Lahore\n\
Las Palmas\n\
Las Vegas\n\
Lausanne\n\
Leeds\n\
Leipzig\n\
Leon\n\
Lille\n\
Linz\n\
Liverpool\n\
Lodz\n\
Lviv\n\
Lyon\n\
Malaga\n\
Malmo\n\
Manchester\n\
Mandalay\n\
Mar del Plata\n\
Maracaibo\n\
Marrakesh\n\
Marseille\n\
Mashhad\n\
Mecca\n\
Medan\n\
Medellin\n\
Medina\n\
Memphis\n\
Miami\n\
Milan\n\
Milwaukee\n\
Minneapolis\n\
Mombasa\n\
Montreal\n\
Mosul\n\
Mumbai\n\
Munich\n\
Nagoya\n\
Nanjing\n\
Nantes\n\
Naples\n\
Nashville\n\
Natal\n\
New Delhi\n\
New Orleans\n\
Nice\n\
Nizhny Novgorod\n\
Nuremberg\n\
Odesa\n\
Oklahoma City\n\
Omaha\n\
Oran\n\
Orlando\n\
Osaka\n\
Ottawa\n\
Palermo\n\
Penang\n\
Perm\n\
Peshawar\n\
Philadelphia\n\
Phuket\n\
Pittsburgh\n\
Port Elizabeth\n\
Portland\n\
Porto\n\
Porto Alegre\n\
Poznan\n\
Pretoria\n\
Puebla\n\
Pune\n\
Quebec\n\
Quezon City\n\
Quito\n\
Rabat\n\
Raleigh\n\
Rawalpindi\n\
Rio de Janeiro\n\
Rosario\n\
Rostov\n\
Rotterdam\n\
Sacramento\n\
Saint Petersburg\n\
Salt Lake City\n\
Salvador\n\
Salzburg\n\
San Antonio\n\
San Diego\n\
San Francisco\n\
San Jose\n\
San Jose\n\
San Juan\n\
Sanaa\n\
Santa Cruz\n\
Sapporo\n\
Saskatoon\n\
Seattle\n\
Seville\n\
Sharjah\n\
Sheffield\n\
Shenzhen\n\
Shiraz\n\
Sochi\n\
St Louis\n\
Stavanger\n\
Strasbourg\n\
Stuttgart\n\
Surabaya\n\
Taichung\n\
Tampa\n\
Tampere\n\
Tangier\n\
Tel Aviv\n\
The Hague\n\
Thessaloniki\n\
Tianjin\n\
Toulouse\n\
Townsville\n\
Tromso\n\
Trondheim\n\
Tucson\n\
Turin\n\
Turku\n\
Ufa\n\
Utrecht\n\
Valencia\n\
Valparaiso\n\
Venice\n\
Washington\n\
Wellington\n\
Wroclaw\n\
Wuhan\n\
Xian\n\
Yaounde\n\
Yokohama\n\
Zanzibar\n\
Zaragoza\n\
";

/// The places whose clocks they have.
#[rustfmt::skip]
pub static CITY_PLACES: &[u16] = &[
    94, 116, 203, 192, 109, 102, 67, 167, 167, 61, 205, 7, 273, 83, 228, 273,
    168, 192, 224, 53, 418, 30, 346, 210, 340, 192, 288, 418, 224, 210, 327, 295,
    273, 340, 45, 210, 309, 273, 167, 345, 58, 121, 53, 364, 173, 210, 53, 234,
    273, 415, 346, 192, 36, 111, 346, 28, 273, 273, 62, 45, 109, 273, 338, 117,
    340, 205, 157, 83, 234, 192, 228, 200, 104, 45, 28, 173, 45, 210, 9, 109,
    30, 74, 327, 340, 83, 45, 379, 117, 407, 418, 327, 61, 67, 210, 340, 58,
    362, 398, 254, 346, 172, 45, 382, 346, 157, 45, 346, 379, 83, 192, 203, 345,
    398, 373, 182, 167, 273, 192, 326, 196, 203, 83, 367, 266, 200, 379, 192, 407,
    1, 379, 64, 182, 70, 213, 418, 210, 45, 254, 295, 398, 210, 407, 200, 295,
    224, 362, 210, 414, 64, 73, 74, 295, 373, 326, 168, 53, 326, 83, 273, 327,
    83, 83, 268, 382, 30, 192, 45, 379, 346, 295, 327, 83, 132, 192, 83, 295,
    266, 45, 200, 83, 83, 6, 273, 379, 382, 327, 196, 415, 182, 273, 36, 273,
    173, 213, 207, 340, 407, 173, 254, 192, 382, 234, 148, 74, 273, 182, 340, 95,
    266, 9, 213, 266, 109, 31, 398, 83, 213, 213, 96, 213, 310, 5, 201, 379,
    319, 213, 224, 116, 210, 346, 373, 266, 83, 288, 295, 45, 168, 367, 273, 155,
    74, 172, 9, 25, 346, 295, 58, 288, 288, 299, 327, 155, 415, 9, 224, 338,
    327, 273, 28, 407, 346, 346, 115, 379, 104, 224,
];
