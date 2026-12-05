from typing import Any, ClassVar, Self


class _NoDefault:
    __slots__ = ()

    _instance: ClassVar["_NoDefault | None"] = None

    def __new__(cls) -> Self:
        if cls._instance is None:
            cls._instance = super().__new__(cls)

        return cls._instance

    def __repr__(self) -> str:
        return "NODEFAULT"

    def __reduce__(self) -> str:
        return "NODEFAULT"


NODEFAULT: Any = _NoDefault()
