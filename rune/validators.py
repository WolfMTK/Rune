from collections.abc import Callable
from dataclasses import dataclass
from typing import (
    Any,
)

from rune.meta import Meta

__all__ = ("AfterValidator",)


@dataclass(frozen=True, slots=True)
class AfterValidator:
    func: Callable[[Any], Any]

    def __post_init__(self) -> None:
        if not callable(self.func):
            raise TypeError("AfterValidator requires a callable")

    def __call__(self, value: Any) -> Any:
        return self.func(value)


def _meta_error_detail(
    value: Any,
    original_value: Any,
    name: str,
    metadata: Meta,
) -> dict[str, Any] | None:
    constraints = (
        (
            "gt",
            lambda value, limit: value > limit,
            "greater_than",
            "Input should be greater than",
        ),
        (
            "ge",
            lambda value, limit: value >= limit,
            "greater_than_equal",
            "Input should be greater than or equal to",
        ),
        (
            "lt",
            lambda value, limit: value < limit,
            "less_than",
            "Input should be less than",
        ),
        (
            "le",
            lambda value, limit: value <= limit,
            "less_than_equal",
            "Input should be less than or equal to",
        ),
        (
            "multiple_of",
            lambda value, limit: value % limit == 0,
            "multiple_of",
            "Input should be a multiple of",
        ),
    )

    for attribute, check, error_type, message in constraints:
        limit = getattr(metadata, attribute)

        if limit is None:
            continue

        try:
            valid = check(value, limit)
        except (TypeError, ValueError, ZeroDivisionError):
            continue

        if not valid:
            return {
                "type": error_type,
                "loc": (name,),
                "msg": f"{message} {limit}",
                "input": original_value,
                "ctx": {attribute: limit},
            }

    return None
