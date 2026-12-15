from collections.abc import Callable, Mapping
from dataclasses import dataclass
from types import MappingProxyType
from typing import Annotated, Any, ClassVar, get_args, get_origin, get_type_hints

from rune.handlers import _WarningHandler

try:
    from annotationlib import get_annotations
except ImportError:
    from inspect import get_annotations

from rune._defaults import _DefaultFactory
from rune._fields import _collect_field_definitions, _is_field_descriptor, get_namespace_annotations
from rune._sentinel import MISSING as _MISSING
from rune._sentinel import NODEFAULT
from rune.fields import FieldInfo, _build_model_signature, _collect_model_fields, _is_computed_field
from rune.rune import _model_finalize
from rune.struct import (
    _ROOT_CONFIG,
    StructConfig,
    _Options,
    _resolve_tag,
)
from rune.struct import (
    Field as _StructField,
)

_MODEL_FORBIDDEN_FIELD_NAMES = frozenset(
    {
        "__weakref__",
        "__dict__",
        "__rune_cached_hash__",
    }
)
_MODEL_EMPTY_DEFAULT_TYPES = (dict, list, set, bytearray)
_MODEL_INVALID_RENAMED_CHARACTERS = frozenset(chr(code) for code in range(0x20)) | {"\\", '"'}
_DEFAULT_MODEL_CONFIG: dict[str, Any] = {
    "strict": False,
    "from_attributes": False,
}


@dataclass(frozen=True, slots=True)
class _ClassOptions:
    dict_: Any
    flags: dict[str, Any]
    options: _Options
    hash_cache: bool
    weakref: Any


def _model_base_order(bases: tuple[type, ...]) -> tuple[type, ...]:
    if len(bases) == 1:
        return bases[0].__mro__

    sequences = [list(base.__mro__) for base in bases] + [list(bases)]
    order = []
    while sequences:
        for sequence in sequences:
            owner = sequence[0]
            if all(owner not in other[1:] for other in sequences):
                break
        else:
            raise TypeError("Cannot create a consistent method resolution order")
        order.append(owner)
        for sequence in sequences:
            if sequence[0] is owner:
                sequence.pop(0)
        sequences = [sequence for sequence in sequences if sequence]
    return tuple(order)


class _ModelClassBuilder:
    def __init__(
        self,
        metaclass: type,
        new_class: Callable[..., type],
        name: str,
        bases: tuple[type, ...],
        namespace: dict[str, Any],
        struct_options: dict[str, Any],
    ) -> None:
        self.metaclass = metaclass
        self.new_class = new_class
        self.name = name
        self.bases = bases
        self.namespace = namespace
        self.struct_options = struct_options
        self.private_annotations: dict[str, Any] = {}
        self.field_infos: dict[str, FieldInfo] = {}
        self.field_order: tuple[str, ...] = ()
        self.layout: _ModelLayoutBuilder | None = None
        self.built: _ClassOptions | None = None
        self.fields: tuple[str, ...] = ()
        self.defaults: tuple[Any, ...] = ()
        self.encode_fields: tuple[str, ...] = ()
        self.positional = 0
        self.model_cls: type | None = None

    def build(self) -> type:
        if self.namespace.pop("__rune_model_root__", False):
            return self.create_root()

        self.validate_namespace()
        self.private_annotations = get_namespace_annotations(self.namespace).copy()
        self.bases = self.prepare_bases()
        self.base_order = _model_base_order(self.bases)
        original_order = self.prepare_namespace()
        self.field_infos = self.namespace["__rune_model_field_infos__"]
        self.field_order = self.namespace["__rune_model_field_order__"]
        self.build_layout(original_order)
        self.layout.construct_slots(
            self.built.weakref,
            self.built.dict_,
            self.built.hash_cache,
        )
        self.prepare_class_metadata()
        self.model_cls = self.new_class(
            self.metaclass,
            self.name,
            self.bases,
            self.layout.namespace,
            **self.struct_options,
        )
        self.finalize_class()
        self.register_private_attributes()
        type.__setattr__(
            self.model_cls,
            "__rune_class_ready__",
            True,
        )
        self.run_init_subclass()
        return self.model_cls

    def create_root(self) -> type:
        model_cls = self.new_class(
            self.metaclass,
            self.name,
            self.bases,
            self.namespace,
        )
        metadata = {
            "__rune_options__": _Options(),
            "__rune_config__": _ROOT_CONFIG,
            "__rune_positional__": 0,
            "__model_fields__": MappingProxyType({}),
            "__model_simple_input__": False,
            "__model_aliases__": MappingProxyType({}),
            "__model_field_exclude__": frozenset(),
            "__model_exclude_if__": MappingProxyType({}),
            "__model_layout_fields__": (),
            "__model_layout_encode_fields__": (),
            "__model_layout_positional__": 0,
            "__model_computed_fields__": (),
            "__model_private_attributes__": MappingProxyType({}),
        }

        for key, value in metadata.items():
            type.__setattr__(model_cls, key, value)

        _model_finalize(model_cls, (), (), (), 0, _ROOT_CONFIG)
        self.metaclass._root = model_cls
        return model_cls

    def validate_namespace(self) -> None:
        for attribute in ("__init__", "__new__", "__slots__"):
            if attribute in self.namespace:
                raise TypeError(f"BaseModel types cannot define {attribute}")

        annotations = get_namespace_annotations(self.namespace)
        inherited_class_vars = {
            name
            for base in self.bases
            for owner in base.__mro__
            for name, annotation in getattr(owner, "__annotations__", {}).items()
            if self._looks_like_class_var(annotation)
        }

        for name, value in self.namespace.items():
            if name.startswith("_") and isinstance(value, (FieldInfo, _StructField)):
                suggested_name = name.lstrip("_") or "my_field"
                raise TypeError(
                    "Fields must not use names with leading underscores; "
                    f"e.g., use {suggested_name!r} instead of {name!r}"
                )

            if (
                name in annotations
                or name in inherited_class_vars
                or name.startswith("_")
                or name == "model_config"
            ):
                continue

            if isinstance(value, (_StructField, FieldInfo)):
                raise TypeError(f"Field {name!r} requires a type annotation")

            if _is_field_descriptor(value):
                continue

            raise TypeError(
                f"A non-annotated attribute was detected: `{name} = {value!r}`. "
                "All model fields require a type annotation; "
                f"if `{name}` is not meant to be a field, you may be able to resolve "
                "this error by annotating it as a `ClassVar` or updating "
                "`model_config['ignored_types']`."
            )

    def prepare_bases(self) -> tuple[type, ...]:
        root = self.metaclass._root

        if any(root in base.__mro__ for base in self.bases):
            return self.bases

        return (
            *(base for base in self.bases if base is not object),
            root,
        )

    def prepare_namespace(self) -> tuple[str, ...]:
        self.namespace["model_config"] = self._merge_config()
        definitions = _collect_field_definitions(
            self.namespace,
            include_private=False,
            exclude_descriptors=True,
            allow_unresolved_classvar=True,
        )
        self.local_fields = tuple(definition.name for definition in definitions)
        _WarningHandler(
            self.name,
            self.bases,
            self.namespace,
        ).warn_shadowed_attributes(definitions)
        self._validate_field_annotations(definitions)
        field_infos = _collect_model_fields(self.base_order, definitions)

        for name in field_infos:
            if name in self.namespace and name not in self.local_fields:
                raise TypeError(f"Attribute {name!r} conflicts with an inherited model field")

        self.field_values = {
            name: self.namespace.pop(name) for name in self.local_fields if name in self.namespace
        }

        self.namespace["__rune_model_field_infos__"] = field_infos
        self.namespace["__rune_model_field_order__"] = tuple(field_infos)
        self.namespace["__annotations__"] = {
            name: annotation
            for name, annotation in get_namespace_annotations(self.namespace).items()
            if not name.startswith("_")
        }
        return tuple(definition.name for definition in definitions)

    def build_layout(self, original_order: tuple[str, ...]) -> None:
        self.layout = _ModelLayoutBuilder(dict(self.namespace))

        for base in reversed(self.bases):
            self.layout.collect_base(base)

        for owner in reversed(self.base_order):
            self.layout.collect_base_fields(owner)

        self.built = self.build_options()
        layout_order = tuple(
            sorted(
                original_order,
                key=lambda field: not self.field_infos[field].is_required,
            )
        )
        self.layout.collect_fields(
            field_infos=self.field_infos,
            field_order=layout_order,
            field_values=self.field_values,
            kw_only=bool(self.struct_options.pop("kw_only", False)),
        )
        self.fields, self.defaults, self.positional = self.layout.construct_fields()
        self.encode_fields = self.layout.construct_encode_fields(self.fields)

    def build_options(self) -> _ClassOptions:
        weakref = self.struct_options.pop("weakref", None)
        dict_ = self.struct_options.pop("dict", None)
        cache_hash = self.struct_options.pop("cache_hash", None)
        options = self.layout.options

        for key in ("tag", "tag_field", "rename"):
            if key in self.struct_options:
                setattr(options, key, self.struct_options.pop(key))

        for key in tuple(self.struct_options):
            if key in options.flags:
                value = self.struct_options.pop(key)

                if value is not None:
                    options.flags[key] = bool(value)

        flags = {
            key: getattr(_ROOT_CONFIG, key) if value is None else value
            for key, value in options.flags.items()
        }
        wants_hash_cache = bool(cache_hash) if cache_hash is not None else self.layout.has_hash_slot

        if wants_hash_cache and not flags["frozen"]:
            raise ValueError("Cannot set cache_hash=True without frozen=True")

        if cache_hash is False and self.layout.has_hash_slot:
            raise ValueError(
                "Cannot set `cache_hash=False` if base class already has `cache_hash=True`"
            )

        options.cache_hash = wants_hash_cache

        if not flags["gc"]:
            if self.layout.has_non_slots_bases:
                raise ValueError(
                    "Cannot set gc=False when inheriting from non-struct types with a __dict__"
                )

            if dict_ or self.layout.has_dict:
                raise ValueError("Cannot set gc=False and dict=True")

            if weakref or self.layout.has_weakref:
                raise ValueError(
                    "Cannot set gc=False and weakref=True at the same time, due to possible "
                    "memory corruption"
                )

        return _ClassOptions(
            dict_,
            flags,
            options,
            wants_hash_cache,
            weakref,
        )

    def finalize_class(self) -> None:
        tag_value, resolved_tag_field = _resolve_tag(
            self.model_cls,
            self.built.options,
            self.encode_fields,
        )
        config = StructConfig(
            tag=tag_value,
            tag_field=resolved_tag_field,
            weakref=self.model_cls.__weakrefoffset__ != 0,
            dict=self.model_cls.__dictoffset__ != 0,
            cache_hash=self.built.hash_cache,
            **self.built.flags,
        )
        type.__setattr__(self.model_cls, "__rune_options__", self.built.options)
        type.__setattr__(self.model_cls, "__rune_config__", config)
        type.__setattr__(self.model_cls, "__rune_positional__", self.positional)
        _model_finalize(
            self.model_cls,
            self.fields,
            self.encode_fields,
            self.defaults,
            len(self.fields) - self.positional,
            config,
        )

    def prepare_class_metadata(self) -> None:
        model_fields = {name: self.field_infos[name].copy() for name in self.field_order}
        aliases = {name: info.alias for name, info in model_fields.items() if info.alias}
        used_aliases = set()
        for name, alias in aliases.items():
            if alias in used_aliases or (alias != name and alias in model_fields):
                raise TypeError(f"Alias {alias!r} for field {name!r} conflicts with another field")
            used_aliases.add(alias)

        computed_fields = [
            name
            for base in self.bases
            for name in base.__dict__.get("__model_computed_fields__", ())
        ]
        computed_fields.extend(
            name for name, value in self.layout.namespace.items() if _is_computed_field(value)
        )
        metadata = {
            "__model_fields__": MappingProxyType(model_fields),
            "__model_simple_input__": not aliases and self.fields == self.encode_fields,
            "__model_required__": frozenset(
                name for name, info in model_fields.items() if info.is_required
            ),
            "__model_aliases__": MappingProxyType(aliases),
            "__model_field_exclude__": frozenset(
                name for name, info in model_fields.items() if info.exclude
            ),
            "__model_exclude_if__": MappingProxyType(
                {
                    name: info.exclude_if
                    for name, info in model_fields.items()
                    if info.exclude_if is not None
                }
            ),
            "__model_layout_fields__": self.fields,
            "__model_layout_encode_fields__": self.encode_fields,
            "__model_layout_positional__": self.positional,
            "__model_computed_fields__": tuple(dict.fromkeys(computed_fields)),
            "__rune_class_attributes__": {},
            "__rune_model_local_fields__": self.local_fields,
            "__rune_class_ready__": False,
        }
        metadata["__rune_signature__"] = _build_model_signature(
            metadata["__model_fields__"],
            self.fields,
            self.positional,
        )
        self.layout.namespace.update(metadata)

    def register_private_attributes(self) -> None:
        private_attributes = {}

        for base in reversed(self.bases):
            inherited = base.__dict__.get("__model_private_attributes__", {})
            private_attributes.update(inherited)

        for name, annotation in self.private_annotations.items():
            if not name.startswith("_"):
                continue

            annotation = self._resolve_private_annotation(name, annotation)
            private_attr = self._get_private_attr(annotation)

            if private_attr is not None:
                private_attributes[name] = private_attr

        type.__setattr__(
            self.model_cls,
            "__model_private_attributes__",
            MappingProxyType(private_attributes),
        )

    def run_init_subclass(self) -> None:
        super(self.model_cls, self.model_cls).__rune_init_subclass__()

    def _merge_config(self) -> dict[str, Any]:
        config = dict(_DEFAULT_MODEL_CONFIG)

        for base in reversed(self.base_order):
            base_config = base.__dict__.get("model_config")
            if base_config is None:
                continue

            if not isinstance(base_config, Mapping):
                raise TypeError(f"{base.__name__}.model_config must be a mapping")

            if len(self.bases) > 1 and "__rune_local_config__" in base.__dict__:
                base_config = {
                    key: value
                    for key, value in base_config.items()
                    if key in base.__rune_local_config__
                    or value != base.__rune_initial_config__.get(key, _MISSING)
                }
            config |= base_config

        if not isinstance(
            owner_config := self.namespace.get("model_config", {}),
            Mapping,
        ):
            raise TypeError("model_config must be a mapping")

        self.namespace["__rune_local_config__"] = dict(owner_config)
        config |= owner_config
        self.namespace["__rune_initial_config__"] = config.copy()
        invalid = next(
            (key for key in _DEFAULT_MODEL_CONFIG if type(config[key]) is not bool),
            None,
        )

        if invalid is not None:
            raise TypeError(f"model_config[{invalid!r}] must be a bool")

        return config

    def _looks_like_class_var(self, annotation: Any) -> bool:
        if annotation is ClassVar or get_origin(annotation) is ClassVar:
            return True

        if not isinstance(annotation, str):
            return False

        annotation = annotation.strip()

        if annotation.startswith("typing."):
            annotation = annotation.removeprefix("typing.")

        return annotation == "ClassVar" or annotation.startswith("ClassVar[")

    def _resolve_private_annotation(self, name: str, annotation: Any) -> Any:
        if not isinstance(annotation, str):
            return annotation

        original_annotations = get_annotations(self.model_cls, eval_str=False)
        type.__setattr__(
            self.model_cls,
            "__annotations__",
            {**original_annotations, name: annotation},
        )

        try:
            return get_type_hints(
                self.model_cls,
                include_extras=True,
            ).get(name, annotation)
        except (NameError, TypeError):
            return annotation
        finally:
            type.__setattr__(
                self.model_cls,
                "__annotations__",
                original_annotations,
            )

    def _get_private_attr(self, annotation: Any) -> Any:
        while get_origin(annotation) is Annotated:
            args = get_args(annotation)

            for metadata in args[1:]:
                if self._is_private_attr(metadata):
                    return metadata

            annotation = args[0]

        return None

    def _is_private_attr(self, value: Any) -> bool:
        return hasattr(value, "default") and hasattr(value, "default_factory")

    def _validate_field_annotations(self, definitions: tuple[Any, ...]) -> None:
        for definition in definitions:
            annotation = definition.annotation

            if (
                definition.has_default
                and isinstance(definition.default, FieldInfo)
                and annotation is definition.default
            ):
                raise TypeError(f"Field {definition.name!r} shadows its type annotation")

            while get_origin(annotation) is Annotated:
                annotation = get_args(annotation)[0]

            if isinstance(annotation, type) and annotation.__name__ == definition.name:
                raise TypeError(f"Field {definition.name!r} shadows its type annotation")

            if isinstance(annotation, str) and annotation.strip() == definition.name:
                raise TypeError(f"Field {definition.name!r} shadows its type annotation")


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

        if base.__weakrefoffset__:
            self.has_weakref = True

        if base.__dictoffset__:
            self.has_dict = True

        if "__rune_class_layout__" not in base.__dict__:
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

    def collect_base_fields(self, base: type) -> None:
        if "__rune_class_layout__" not in base.__dict__:
            return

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
            if name not in base.__dict__.get("__rune_model_local_fields__", ()):
                continue
            info = field_infos[name]
            self.defaults[name] = _get_layout_default(info)

            if index >= positional:
                self.keyword_only.add(name)
            else:
                self.keyword_only.discard(name)

            if name != encode_name:
                self.renamed[name] = encode_name
            else:
                self.renamed.pop(name, None)

    def collect_fields(
        self,
        field_infos: Mapping[str, FieldInfo],
        field_order: tuple[str, ...],
        field_values: Mapping[str, Any],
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

            value = field_values.get(name, _MISSING)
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
