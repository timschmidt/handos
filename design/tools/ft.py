"""Letters as FreeType hints and places them, in 1 bit.

Pillow rounds the height of each letter by itself in this mode, so that some
stood a pixel beside the line. This asks the library that Pillow uses, too."""
import ctypes as C
from ctypes.util import find_library

Long, Int, UInt, Short, Ptr = C.c_long, C.c_int, C.c_uint, C.c_short, C.c_void_p


class Generic(C.Structure):
    _fields_ = [("data", Ptr), ("finalizer", Ptr)]


class Bitmap(C.Structure):
    _fields_ = [("rows", UInt), ("width", UInt), ("pitch", Int), ("buffer", C.POINTER(C.c_ubyte)),
                ("num_grays", C.c_ushort), ("pixel_mode", C.c_ubyte), ("palette_mode", C.c_ubyte), ("palette", Ptr)]


class Slot(C.Structure):
    _fields_ = [("library", Ptr), ("face", Ptr), ("next", Ptr), ("index", UInt), ("generic", Generic), ("metrics", Long * 8),
                ("linear_x", Long), ("linear_y", Long), ("advance_x", Long), ("advance_y", Long), ("format", Int),
                ("bitmap", Bitmap), ("left", Int), ("top", Int)]


class Face(C.Structure):
    _fields_ = [("faces", Long), ("index", Long), ("flags", Long), ("style", Long), ("glyphs", Long), ("family", C.c_char_p),
                ("style_name", C.c_char_p), ("fixed", Int), ("sizes", Ptr), ("maps", Int), ("map_list", Ptr), ("generic", Generic),
                ("box", Long * 4), ("units", C.c_ushort), ("ascender", Short), ("descender", Short), ("height", Short),
                ("max_x", Short), ("max_y", Short), ("line_at", Short), ("line_by", Short), ("slot", C.POINTER(Slot))]


L = C.CDLL(find_library("freetype") or "libfreetype.so.6")
L.FT_New_Face.argtypes = [Ptr, C.c_char_p, Long, C.POINTER(C.POINTER(Face))]
L.FT_Set_Var_Design_Coordinates.argtypes = [C.POINTER(Face), UInt, C.POINTER(Long)]
L.FT_Set_Pixel_Sizes.argtypes = [C.POINTER(Face), UInt, UInt]
L.FT_Get_Char_Index.argtypes = [C.POINTER(Face), C.c_ulong]
L.FT_Load_Char.argtypes = [C.POINTER(Face), C.c_ulong, C.c_int32]
RENDER, MONO = 4, 2 << 16
LIB = Ptr()


def sure(error):
    if error:
        raise OSError(f"FreeType: error {error}")


sure(L.FT_Init_FreeType(C.byref(LIB)))


class Font:
    def __init__(self, path, size, axes=()):
        self.face = C.POINTER(Face)()
        sure(L.FT_New_Face(LIB, str(path).encode(), 0, C.byref(self.face)))
        if axes:
            sure(L.FT_Set_Var_Design_Coordinates(self.face, len(axes), (Long * len(axes))(*[round(a * 65536) for a in axes])))
        sure(L.FT_Set_Pixel_Sizes(self.face, 0, size))

    def has(self, c):
        return L.FT_Get_Char_Index(self.face, ord(c)) != 0

    def glyph(self, c):
        """Rows of 0 and 1, pixels right of the pen, rows above the line, and how far the pen moves."""
        sure(L.FT_Load_Char(self.face, ord(c), RENDER | MONO))
        g = self.face.contents.slot.contents
        b = g.bitmap
        rows = [[b.buffer[y * b.pitch + x // 8] >> (7 - x % 8) & 1 for x in range(b.width)] for y in range(b.rows)]
        return rows, g.left, g.top, max(1, round(g.advance_x / 64))
