from typing import Any

from rune.struct import NODEFAULT


class FieldInfo:
    __slots__ = ("annotation", "default", "default_factory")

    # TODO: Move NODEFAULT to the type
    def __init__(
        self, annotation: Any, default: Any = NODEFAULT, default_factory: Any = NODEFAULT
    ) -> None:
        self.default_factory = default_factory
        self.default = default
        self.annotation = annotation

    @property
    def is_required(self) -> bool:
        return self.default is NODEFAULT and self.default_factory is NODEFAULT

    def __repr__(self) -> str:
        return (
            f"ModelField("
            f"annotation={self.annotation!r}, "
            f"default={self.default!r}, "
            f"default_factory={self.default_factory!r}"
            ")"
        )
