from typing import Any, Generic, TypeVar

import rune

__all__ = [
    "TypeAdapter",
]

T = TypeVar("T")


class TypeAdapter(Generic[T]):
    def __init__(
        self,
        type: Any,
    ) -> None:
        self.type = type

    def validate_python(
        self,
        obj: Any,
        /,
        strict: bool | None = None,
    ) -> T:
        """Validate a Python object against the model."""
        return rune.convert(
            obj,
            type=self.type,
            strict=strict if strict is not None else True,
        )

    def validate_json(
        self,
        data: str | bytes | bytearray,
        /,
        strict: bool | None = None,
    ) -> T:
        """Validate a JSON string or bytes against the model."""
        decoder = rune.json.Decoder(
            self.type,
            strict=strict if strict is not None else True,
        )
        return decoder.decode(self._as_bytes(data))

    def _as_bytes(self, data: str | bytes | bytearray) -> bytes:
        if isinstance(data, str):
            return data.encode("utf-8")
        elif isinstance(data, bytearray):
            return bytes(data)
        elif isinstance(data, bytes):
            return data
        raise TypeError(f"Expected str, bytes or bytearray, got {type(data).__name__}")
