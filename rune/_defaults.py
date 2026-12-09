from collections.abc import Callable
from typing import Any

__all__ = ("_DefaultFactory",)


class _DefaultFactory:
    __slots__ = ("factory",)

    def __init__(self, factory: Callable[[], Any]) -> None:
        self.factory = factory

    def __repr__(self) -> str:
        return f"Factory({self.factory!r})"
