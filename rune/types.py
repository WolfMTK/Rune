from collections.abc import Callable
from typing import Any, Literal, TypeVar

AnyCallableT = TypeVar(
    "AnyCallableT",
    bound=Callable[
        ...,
        Any,
    ],
)

ExtraValues = Literal["allow", "ignore", "forbid"]
