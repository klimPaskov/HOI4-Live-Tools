"""Little-endian scalar reads shared by the Windows, macOS and Linux memory readers.

Each platform subclasses ReadPrimitives and supplies one exact, bounded,
ownership-checked read(address, size). This layer only turns those bytes into
numbers: it neither finds processes, opens native handles, writes memory nor
decodes ABI-specific strings.
"""
import struct

# name -> struct code; the byte count is the code's own size.
_SCALARS = {
    "u8": "B", "u16": "H", "u32": "I", "i32": "i",
    "u64": "Q", "i64": "q", "f32": "f", "f64": "d",
}


def _decode(code):
    layout = struct.Struct("<" + code)

    def scalar(self, address):
        return layout.unpack(self.read(address, layout.size))[0]

    scalar.__doc__ = "Read one little-endian %r value at address." % code
    return scalar


class ReadPrimitives:
    """Typed scalar reads over a platform's exact read()."""

    def read(self, address, size):
        raise NotImplementedError("the platform must supply an exact guarded read")


for _name, _code in _SCALARS.items():
    _method = _decode(_code)
    _method.__name__ = _name
    _method.__qualname__ = "ReadPrimitives." + _name
    setattr(ReadPrimitives, _name, _method)
del _name, _code, _method
