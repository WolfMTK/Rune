from typing import Any, Generic, TypeVar

import rune

__all__ = [
    "TypeAdapter",
]

T = TypeVar("T")


def _inline_schema(value: Any, definitions: dict[str, Any], seen: set[str]) -> Any:
    if isinstance(value, dict):
        ref = value.get("$ref")
        if isinstance(ref, str) and ref.startswith("#/$defs/"):
            name = ref.rsplit("/", 1)[-1]
            if name in seen:
                return value
            return _inline_schema(definitions[name], definitions, seen | {name})
        return {
            key: _inline_schema(item, definitions, seen)
            for key, item in value.items()
            if key != "$defs"
        }
    if isinstance(value, list):
        return [_inline_schema(item, definitions, seen) for item in value]
    return value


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

    def dump_python(self, instance: T, **kwargs: Any) -> Any:
        """Dump an instance of the adapted type to a Python object."""
        instance = self.validate_python(instance)
        return rune.to_builtins(instance, **kwargs)

    def dump_json(self, instance: T, **kwargs) -> bytes:
        """Serialize an instance of the adapted type to JSON."""
        instance = self.validate_python(instance)
        return rune.json.encode(instance, **kwargs)

    def json_schema(self, /, by_alias: bool = True) -> dict[str, Any]:
        """Generate a JSON schema for the adapted type."""
        schema = rune.json.schema(self.type)
        if by_alias or "$ref" not in schema:
            return schema
        return _inline_schema(schema, schema.get("$defs", {}), set())

    def _as_bytes(self, data: str | bytes | bytearray) -> bytes:
        if isinstance(data, str):
            return data.encode("utf-8")
        elif isinstance(data, bytearray):
            return bytes(data)
        elif isinstance(data, bytes):
            return data
        raise TypeError(f"Expected str, bytes or bytearray, got {type(data).__name__}")
