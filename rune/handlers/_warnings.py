import warnings
from collections.abc import Iterator
from inspect import getattr_static
from itertools import takewhile
from types import MemberDescriptorType
from typing import Any

from rune._sentinel import MISSING as _MISSING

__all__ = ("_WarningHandler",)


class _WarningHandler:
    def __init__(
        self,
        name: str,
        bases: tuple[type, ...],
        namespace: dict[str, Any],
    ) -> None:
        self.class_name = namespace.get("__qualname__", name)
        self.bases = bases

    def warn_shadowed_attributes(self, definitions) -> None:
        for definition in definitions:
            name = definition.name
            base = next(
                filter(
                    lambda base: self._is_shadowed(name, base),
                    self.bases,
                ),
                None,
            )

            if base is None:
                continue

            warnings.warn(
                f'Field name "{name}" in "{self.class_name}" shadows an '
                f'attribute in parent "{base.__qualname__}"',
                UserWarning,
                stacklevel=4,
            )

    def _iter_visible_owners(
        self,
        name: str,
        base: type,
    ) -> Iterator[type]:
        owners = iter(base.__mro__)
        first = next(owners, None)

        if first is None:
            return

        yield first
        yield from takewhile(
            lambda owner: (
                name
                not in type.__getattribute__(owner, "__dict__").get(
                    "__rune_model_local_fields__", ()
                )
            ),
            owners,
        )

    def _is_shadowed(self, name: str, base: type) -> bool:
        if any(
            name in type.__getattribute__(owner, "__dict__").get("__rune_class_attributes__", {})
            for owner in self._iter_visible_owners(name, base)
        ):
            return True

        value = getattr_static(base, name, _MISSING)

        if value is _MISSING:
            return False

        return not (
            isinstance(value, MemberDescriptorType)
            and name in getattr(base, "__model_fields__", ())
        )
