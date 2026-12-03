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
