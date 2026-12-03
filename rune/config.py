from typing import TypedDict

from rune.types import ExtraValues

__all__ = [
    "ConfigDict",
]


class ConfigDict(TypedDict, total=False):
    extra: ExtraValues | None
    strict: bool
    frozen: bool
    use_enum_values: bool
    validate_assignment: bool
    validate_default: bool
    validate_by_alias: bool
    validate_by_name: bool
    arbitrary_types_allowed: bool
    from_attributes: bool
    serialize_by_alias: bool
    str_to_lower: bool
    str_to_upper: bool
    str_strip_whitespace: bool
    str_min_length: int
    str_max_length: int | None
    coerce_numbers_to_str: bool
