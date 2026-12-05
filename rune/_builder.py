from collections.abc import Mapping
from typing import Any

from rune._defaults import _DefaultFactory
from rune._sentinel import NODEFAULT
from rune.field import FieldInfo
from rune.rune import _StructMixin
from rune.struct import (
    Field as _StructField,
)
from rune.struct import _Options

_MODEL_FORBIDDEN_FIELD_NAMES = frozenset(
    {
        "__weakref__",
        "__dict__",
        "__rune_cached_hash__",
    }
)
_MISSING = object()
_MODEL_EMPTY_DEFAULT_TYPES = (dict, list, set, bytearray)
_MODEL_INVALID_RENAMED_CHARACTERS = frozenset(chr(code) for code in range(0x20)) | {"\\", '"'}


class _ModelLayoutBuilder:
    def __init__(self, namespace: dict[str, Any]) -> None:
        self.namespace = namespace
        self.options = _Options()
        self.defaults: dict[str, Any] = {}
        self.keyword_only: set[str] = set()
        self.renamed: dict[str, str] = {}
        self.slots: list[str] = []
        self.has_weakref = False
        self.has_dict = False
        self.has_hash_slot = False
        self.has_non_slots_bases = False

    def collect_base(self, base: type) -> None:
        if not isinstance(base, type):
            raise TypeError("All base classes must be types")

        if base is _StructMixin:
            return

        if base.__weakrefoffset__:
            self.has_weakref = True

        if base.__dictoffset__:
            self.has_dict = True

        if "__rune_struct__" not in base.__dict__:
            if base.__dictoffset__:
                self.has_non_slots_bases = True

            for attribute in ("__init__", "__new__"):
                if attribute in base.__dict__:
                    raise TypeError(f"BaseModel base classes cannot define {attribute}")

            return

        options: _Options = base.__dict__["__rune_options__"]

        if options.cache_hash:
            self.has_hash_slot = True
            self.options.cache_hash = True

        for attribute in ("tag_field", "tag", "rename"):
            if (field := getattr(options, attribute, None)) is not None:
                setattr(self.options, attribute, field)

        for name, value in options.flags.items():
            if value is not None:
                self.options.flags[name] = value

        fields = base.__dict__.get("__model_layout_fields__")
        encode_fields = base.__dict__.get("__model_layout_encode_fields__")
        positional = base.__dict__.get("__model_layout_positional__")

        if fields is None or encode_fields is None or positional is None:
            raise TypeError(
                "BaseModel cannot inherit from a Struct type without model layout metadata"
            )

        field_infos = base.__dict__.get("__model_fields__")

        if field_infos is None:
            raise TypeError("BaseModel base class has no model field metadata")

        for index, (name, encode_name) in enumerate(zip(fields, encode_fields, strict=True)):
            info = field_infos[name]
            self.defaults[name] = _get_layout_default(info)

            if index >= positional:
                self.keyword_only.add(name)
            else:
                self.keyword_only.discard(name)

            if name != encode_name:
                self.renamed[name] = encode_name

    def collect_fields(
        self,
        field_infos: Mapping[str, FieldInfo],
        field_order: tuple[str, ...],
        kw_only: bool,
    ) -> None:
        for name in field_order:
            if name in _MODEL_FORBIDDEN_FIELD_NAMES:
                raise TypeError(f"Cannot have a model field named {name!r}")

            info = field_infos[name]

            if name not in self.defaults:
                self.slots.append(name)

            if kw_only:
                self.keyword_only.add(name)
            else:
                self.keyword_only.discard(name)

            value = self.namespace.get(name, _MISSING)
            self._process_rename(name, value)
            self.defaults[name] = _get_layout_default(info)

    def construct_fields(
        self,
    ) -> tuple[tuple[str, ...], tuple[Any, ...], int]:
        fields: list[str] = []
        defaults: list[Any] = []

        for name, default in self.defaults.items():
            if name in self.keyword_only:
                continue

            fields.append(name)

            if default is NODEFAULT:
                if defaults:
                    raise TypeError(
                        f"Required field '{name}' cannot follow optional "
                        "fields. Either reorder the model fields, or set "
                        "`kw_only=True` in the model definition."
                    )
            else:
                defaults.append(default)

        positional = len(fields)

        for name, default in self.defaults.items():
            if name not in self.keyword_only:
                continue

            fields.append(name)

            if defaults or default is not NODEFAULT:
                defaults.append(default)

        return tuple(fields), tuple(defaults), positional

    def construct_encode_fields(
        self,
        fields: tuple[str, ...],
    ) -> tuple[str, ...]:
        if not self.renamed:
            return fields

        encode_fields = tuple(self.renamed.get(name, name) for name in fields)

        if len(set(encode_fields)) != len(encode_fields):
            raise ValueError("Multiple fields rename to the same name, field names must be unique")

        for name in encode_fields:
            if _MODEL_INVALID_RENAMED_CHARACTERS.intersection(name):
                raise ValueError(
                    "Renamed field names must not contain '\\', '\"', "
                    "or control characters "
                    f"('\\u0000' to '\\u001F') - '{name}' is invalid"
                )

        return encode_fields

    def construct_slots(
        self,
        weakref: bool | None,
        dict_: bool | None,
        cache_hash: bool,
    ) -> None:
        if weakref and not self.has_weakref:
            self.slots.append("__weakref__")
        elif weakref is False and self.has_weakref:
            raise ValueError("Cannot set `weakref=False` if base class already has `weakref=True`")

        if dict_ and not self.has_dict:
            self.slots.append("__dict__")
        elif dict_ is False and self.has_dict:
            raise ValueError("Cannot set `dict=False` if base class already has `dict=True`")

        if cache_hash and not self.has_hash_slot:
            self.slots.append("__rune_cached_hash__")

        self.namespace["__slots__"] = tuple(sorted(self.slots))

    def _process_rename(self, name: str, value: Any) -> None:
        if isinstance(value, _StructField) and value.name is not None:
            if value.name == name:
                self.renamed.pop(name, None)
            else:
                self.renamed[name] = value.name
            return

        rename = self.options.rename

        if rename is None:
            return

        if isinstance(rename, str):
            if rename == "lower":
                renamed = name.lower()
            elif rename == "upper":
                renamed = name.upper()
            elif rename == "camel":
                renamed = _camel(name, False)
            elif rename == "pascal":
                renamed = _camel(name, True)
            elif rename == "kebab":
                renamed = name.strip("_").replace("_", "-")
            else:
                raise ValueError(f"rename={rename!r} is unsupported")
        elif callable(rename):
            renamed = rename(name)
        elif isinstance(rename, Mapping):
            renamed = rename.get(name, name)
        else:
            raise TypeError("`rename` must be a str, callable, or mapping")

        if renamed is None:
            renamed = name

        if type(renamed) is not str:
            raise TypeError(
                f"Expected rename to return a `str` or `None`, got `{type(renamed).__name__}`"
            )

        if renamed == name:
            self.renamed.pop(name, None)
        else:
            self.renamed[name] = renamed


def _camel(name: str, capitalize_first: bool) -> str:
    parts = name.split("_")

    if len(parts) == 1 and not capitalize_first:
        return name

    result = []
    first = True

    for part in parts:
        if first and not part:
            result.append("_")
            continue

        result.append(part.title() if not first or capitalize_first else part)
        first = False

    return "".join(result)


def _get_layout_default(info: FieldInfo) -> Any:
    if info.default_factory is not NODEFAULT:
        factory = info.default_factory

        if factory is tuple:
            return ()

        if factory is frozenset:
            return frozenset()

        return _DefaultFactory(factory)

    value = info.default

    if value is NODEFAULT:
        return NODEFAULT

    if type(value) in _MODEL_EMPTY_DEFAULT_TYPES:
        if value:
            raise TypeError(
                f"Using a non-empty mutable collection ({value!r}) "
                "as a default value is unsafe. Instead configure a "
                "`default_factory` for this field."
            )

        return _DefaultFactory(type(value))

    return value
