from typing import Any, ClassVar, Self

__all__ = (
    "MISSING",
    "NODEFAULT",
)


class _Sentinel:
    __slots__ = ()

    _instance: ClassVar[Any] = None
    _name: ClassVar[str]

    def __new__(cls) -> Self:
        if cls._instance is None:
            cls._instance = super().__new__(cls)

        return cls._instance

    def __repr__(self) -> str:
        return self._name

    def __reduce__(self) -> str:
        return self._name


class _NoDefault(_Sentinel):
    _name = "NODEFAULT"


class _Missing(_Sentinel):
    _name = "MISSING"


NODEFAULT: Any = _NoDefault()
MISSING: Any = _Missing()
