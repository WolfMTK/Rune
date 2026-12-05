from collections.abc import Mapping
from contextvars import ContextVar
from copy import copy, deepcopy
from dataclasses import dataclass
from inspect import Parameter, Signature
from types import MappingProxyType
from typing import Any, ClassVar, Self, cast, get_origin

from rune import json, to_builtins
from rune._builder import _ModelLayoutBuilder
from rune._fields import (
    _collect_field_definitions,
    get_namespace_annotations,
)
from rune._sentinel import NODEFAULT
from rune.exceptions import ValidationError
from rune.field import FieldInfo
from rune.rune import _struct_finalize, _StructMixin, convert, force_setattr
from rune.struct import (
    _ROOT_CONFIG,
    StructConfig,
    _is_default,
    _Options,
    _resolve_tag,
    _StructMethods,
)
from rune.struct import (
    Field as _StructField,
)

_VALIDATING: ContextVar[bool] = ContextVar("_rune_model_validating", default=False)
_DEFAULT_MODEL_CONFIG: dict[str, Any] = {
    "strict": False,
    "from_attributes": False,
}


def _model_dec_hook(target: Any, value: Any) -> Any:
    if isinstance(target, type) and not isinstance(value, target):
        return target(value)
    return value


def _is_computed_field(value: Any) -> bool:
    info = getattr(value, "decorator_info", None)
    return info is not None and type(info).__name__ == "ComputedFieldInfo"


def _looks_like_class_var(annotation: Any) -> bool:
    if annotation is ClassVar or get_origin(annotation) is ClassVar:
        return True

    if not isinstance(annotation, str):
        return False

    annotation = annotation.strip()

    if annotation.startswith("typing."):
        annotation = annotation.removeprefix("typing.")

    return annotation == "ClassVar" or annotation.startswith("ClassVar[")


def _class_cache(cls: type, name: str) -> dict[Any, Any]:
    if (cache := cls.__dict__.get(name)) is None:
        cache = {}
        type.__setattr__(cls, name, cache)
    return cache


def _model_field_annotations(
    namespace: dict[str, Any],
) -> tuple[tuple[str, Any], ...]:
    return tuple(
        (definition.name, definition.annotation)
        for definition in _collect_field_definitions(
            namespace,
            include_private=False,
            exclude_descriptors=True,
        )
    )


def _build_signature(cls: type) -> Signature:
    parameters = []
    model_fields = cls.__model_fields__

    for name in cls.__model_layout_fields__:
        info = model_fields[name]
        default = info.get_default()

        if default is NODEFAULT:
            default = Parameter.empty

        parameters.append(
            Parameter(
                name,
                Parameter.POSITIONAL_OR_KEYWORD,
                default=default,
                annotation=info.annotation,
            )
        )

    return Signature(parameters)


@dataclass(frozen=True, slots=True)
class _ClassOptions:
    dict_: Any
    flags: dict[str, Any]
    options: _Options
    hash_cache: bool
    weakref: Any


@dataclass(slots=True)
class _ModelField:
    name: str
    info: FieldInfo
    kw_only: bool = False


class BaseModelMeta(type):
    _root: ClassVar[type]

    def __new__(
        cls,
        name: str,
        bases: tuple[type, ...],
        namespace: dict[str, Any],
        **struct_options: Any,
    ) -> Any:
        if namespace.pop("__rune_model_root__", False):
            return cls._create_root(name, bases, namespace)

        BaseModelMeta._validate_namespace(bases, namespace)
        bases = cls._prepare_bases(bases)
        original_order = cls._prepare_namespace(bases, namespace)
        field_infos = namespace["__rune_model_field_infos__"]
        model_field_order = namespace["__rune_model_field_order__"]
        builder = _ModelLayoutBuilder(dict(namespace))

        for base in reversed(bases):
            builder.collect_base(base)

        layout_order = tuple(
            sorted(original_order, key=lambda field: not field_infos[field].is_required)
        )
        builder.collect_fields(
            field_infos=field_infos,
            field_order=layout_order,
            kw_only=bool(struct_options.pop("kw_only", False)),
        )
        fields, defaults, positional = builder.construct_fields()
        encode_fields = builder.construct_encode_fields(fields)
        built = BaseModelMeta._build_options(builder, struct_options)
        builder.construct_slots(
            built.weakref,
            built.dict_,
            built.hash_cache,
        )
        _cls = type.__new__(
            cls,
            name,
            bases,
            builder.namespace,
            **struct_options,
        )
        cls._finalize_class(
            _cls,
            built,
            fields,
            defaults,
            encode_fields,
            positional,
        )
        cls._register_model_fields(
            _cls,
            field_infos,
            model_field_order,
            fields,
            encode_fields,
            positional,
        )
        inherited_computed = [
            name for base in bases for name in getattr(base, "__model_computed_fields__", ())
        ]
        own_computed = [
            name for name, value in builder.namespace.items() if _is_computed_field(value)
        ]
        type.__setattr__(
            _cls,
            "__model_computed_fields__",
            tuple(dict.fromkeys([*inherited_computed, *own_computed])),
        )
        return _cls

    def __call__(cls, *args: Any, **kwargs: Any) -> Any:
        if _VALIDATING.get():
            return super().__call__(*args, **kwargs)

        model_fields: Mapping[str, FieldInfo] = cls.__model_fields__
        for name, alias in cls.__model_aliases__.items():
            if alias in kwargs:
                value = kwargs.pop(alias)
                kwargs.setdefault(name, value)

        extras: dict[str, Any] = {}
        for key in kwargs.keys() - model_fields.keys():
            extras[key] = kwargs.pop(key)

        bound = cls.__signature__.bind_partial(*args, **kwargs)
        arguments = dict(bound.arguments)

        missing = [
            name
            for name, info in model_fields.items()
            if info.is_required and name not in arguments
        ]
        if missing:
            details = [
                {"type": "missing", "loc": (name,), "msg": "Field required", "input": arguments}
                for name in missing
            ]
            raise ValidationError(
                f"{len(missing)} validation error(s) for {cls.__name__}",
                details=details,
            )

        instance = cls.model_validate(arguments)
        force_setattr(instance, "__rune_fields_set__", frozenset(arguments))

        if extras:
            extra_mode = cls.model_config.get("extra", "ignore") or "ignore"
            if extra_mode == "forbid":
                names = ", ".join(map(repr, extras))
                raise ValidationError(f"Extra inputs are not permitted: {names}")
            if extra_mode == "allow":
                force_setattr(instance, "__rune_extra__", extras)
        return instance

    @staticmethod
    def _register_model_fields(
        cls: type,
        field_infos: Mapping[str, FieldInfo],
        field_order: tuple[str, ...],
        layout_fields: tuple[str, ...],
        layout_encode_fields: tuple[str, ...],
        layout_positional: int,
    ) -> None:
        model_fields = {name: field_infos[name].copy() for name in field_order}

        metadata = {
            "__model_fields__": MappingProxyType(model_fields),
            "__model_aliases__": MappingProxyType(
                {name: info.alias for name, info in model_fields.items() if info.alias}
            ),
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
            "__model_layout_fields__": layout_fields,
            "__model_layout_encode_fields__": layout_encode_fields,
            "__model_layout_positional__": layout_positional,
        }

        for key, value in metadata.items():
            type.__setattr__(cls, key, value)

    @staticmethod
    def _finalize_class(
        cls: type,
        built: _ClassOptions,
        fields: tuple[str, ...],
        defaults: tuple[Any, ...],
        encode_fields: tuple[str, ...],
        positional: int,
    ) -> None:
        tag_value, resolved_tag_field = _resolve_tag(cls, built.options, encode_fields)
        config = StructConfig(
            tag=tag_value,
            tag_field=resolved_tag_field,
            weakref=cls.__weakrefoffset__ != 0,
            dict=cls.__dictoffset__ != 0,
            cache_hash=built.hash_cache,
            **built.flags,
        )
        type.__setattr__(cls, "__rune_options__", built.options)
        type.__setattr__(cls, "__rune_config__", config)
        type.__setattr__(cls, "__rune_positional__", positional)
        _struct_finalize(
            cls,
            fields,
            encode_fields,
            defaults,
            len(fields) - positional,
            config,
        )

    @staticmethod
    def _build_options(
        builder: _ModelLayoutBuilder,
        struct_options: dict[str, Any],
    ) -> _ClassOptions:
        weakref = struct_options.pop("weakref", None)
        dict_ = struct_options.pop("dict", None)
        cache_hash = struct_options.pop("cache_hash", None)
        options = builder.options

        for key in ("tag", "tag_field", "rename"):
            if key in struct_options:
                setattr(options, key, struct_options.pop(key))

        for key in tuple(struct_options):
            if key in options.flags:
                value = struct_options.pop(key)
                if value is not None:
                    options.flags[key] = bool(value)

        flags = {
            key: getattr(_ROOT_CONFIG, key) if value is None else value
            for key, value in options.flags.items()
        }
        wants_hash_cache = bool(cache_hash) if cache_hash is not None else builder.has_hash_slot

        if wants_hash_cache and not flags["frozen"]:
            raise ValueError("Cannot set cache_hash=True without frozen=True")

        if cache_hash is False and builder.has_hash_slot:
            raise ValueError(
                "Cannot set `cache_hash=False` if base class already has `cache_hash=True`"
            )

        options.cache_hash = wants_hash_cache

        if not flags["gc"]:
            if builder.has_non_slots_bases:
                raise ValueError(
                    "Cannot set gc=False when inheriting from non-struct types with a __dict__"
                )
            if dict_ or builder.has_dict:
                raise ValueError("Cannot set gc=False and dict=True")
            if weakref or builder.has_weakref:
                raise ValueError(
                    "Cannot set gc=False and weakref=True at the same time, due to possible "
                    "memory corruption"
                )

        return _ClassOptions(dict_, flags, options, wants_hash_cache, weakref)

    @staticmethod
    def _prepare_namespace(
        bases: tuple[type, ...],
        namespace: dict[str, Any],
    ) -> tuple[str, ...]:
        namespace["model_config"] = _merge_model_config(bases, namespace)

        annotations = _model_field_annotations(namespace)
        fields = _collect_model_fields(bases, namespace)

        for field in fields:
            namespace.pop(field.name, None)

        namespace["__rune_model_field_infos__"] = {field.name: field.info for field in fields}
        namespace["__rune_model_field_order__"] = tuple(field.name for field in fields)
        namespace["__annotations__"] = {
            name: annotation
            for name, annotation in get_namespace_annotations(namespace).items()
            if not name.startswith("_")
        }

        return tuple(name for name, _ in annotations)

    @classmethod
    def _prepare_bases(
        mcls,
        bases: tuple[type, ...],
    ) -> tuple[type, ...]:
        if any("__rune_struct__" in base.__dict__ for base in bases):
            return bases

        return *(base for base in bases if base is not object), mcls._root

    @classmethod
    def _create_root(
        cls,
        name: str,
        bases: tuple[type, ...],
        namespace: dict[str, Any],
    ):
        _cls = type.__new__(cls, name, bases, namespace)
        metadata = {
            "__rune_options__": _Options(),
            "__rune_config__": _ROOT_CONFIG,
            "__rune_positional__": 0,
            "__model_fields__": MappingProxyType({}),
            "__model_aliases__": MappingProxyType({}),
            "__model_field_exclude__": frozenset(),
            "__model_exclude_if__": MappingProxyType({}),
            "__model_layout_fields__": (),
            "__model_layout_encode_fields__": (),
            "__model_layout_positional__": 0,
            "__model_computed_fields__": (),
        }

        for key, value in metadata.items():
            type.__setattr__(_cls, key, value)
        _struct_finalize(_cls, (), (), (), 0, _ROOT_CONFIG)

        cls._root = _cls
        return _cls

    @staticmethod
    def _validate_namespace(bases: tuple[type, ...], namespace: dict[str, Any]):
        for attribute in ("__init__", "__new__", "__slots__"):
            if attribute in namespace:
                raise TypeError(f"BaseModel types cannot define {attribute}")

        annotations = get_namespace_annotations(namespace)
        inherited_class_vars = {
            name
            for base in bases
            for name, annotation in getattr(base, "__annotations__", {}).items()
            if _looks_like_class_var(annotation)
        }
        for name, value in namespace.items():
            if (
                name in annotations
                or name in inherited_class_vars
                or name.startswith("_")
                or name == "model_config"
            ):
                continue
            if isinstance(value, (_StructField, FieldInfo)):
                raise TypeError(f"Field {name!r} requires a type annotation")
            if callable(value) or hasattr(value, "__get__"):
                continue
            raise TypeError(
                f"A non-annotated attribute was detected: `{name} = {value!r}`. "
                "All model fields require a type annotation; "
                f"if `{name}` is not meant to be a field, you may be able to resolve "
                "this error by annotating it as a `ClassVar` or updating "
                "`model_config['ignored_types']`."
            )

    @property
    def model_fields(cls) -> Mapping[str, FieldInfo]:
        return cls.__model_fields__

    @property
    def model_computed_fields(cls) -> tuple[str, ...]:
        return cls.__model_computed_fields__

    @property
    def __struct_fields__(cls) -> tuple[str, ...]:
        return cls.__dict__["__rune_struct__"].fields

    @property
    def __struct_encode_fields__(cls) -> tuple[str, ...]:
        return cls.__dict__["__rune_struct__"].encode_fields

    @property
    def __struct_defaults__(cls) -> tuple[Any, ...]:
        return cls.__dict__["__rune_struct__"].defaults

    @property
    def __struct_config__(cls) -> StructConfig:
        return cls.__dict__["__rune_config__"]

    @property
    def __match_args__(cls) -> tuple[str, ...]:
        return cls.__model_layout_fields__[: cls.__model_layout_positional__]

    @property
    def __signature__(cls) -> Signature:
        if (signature := cls.__dict__.get("__rune_signature__")) is None:
            signature = _build_signature(cls)
            type.__setattr__(cls, "__rune_signature__", signature)
        return signature


def _merge_model_config(
    bases: tuple[type, ...],
    namespace: dict[str, Any],
) -> dict[str, Any]:
    config = dict(_DEFAULT_MODEL_CONFIG)

    for base in reversed(bases):
        if (base_config := getattr(base, "model_config", None)) is None:
            continue

        if not isinstance(base_config, Mapping):
            raise TypeError(f"{base.__name__}.model_config must be a mapping")
        config |= base_config

    if not isinstance(owner_config := namespace.get("model_config", {}), Mapping):
        raise TypeError("model_config must be a mapping")

    config |= owner_config
    invalid = next(
        (key for key in _DEFAULT_MODEL_CONFIG if type(config[key]) is not bool),
        None,
    )

    if invalid is not None:
        raise TypeError(f"model_config[{invalid!r}] must be a bool")

    return config


class BaseModel(_StructMixin, _StructMethods, metaclass=BaseModelMeta):
    __rune_model_root__ = True
    model_config: ClassVar[dict[str, Any]] = _DEFAULT_MODEL_CONFIG.copy()

    @property
    def model_fields_set(self) -> frozenset[str]:
        return self.__dict__.get("__rune_fields_set__", frozenset(type(self).model_fields))

    @property
    def model_extra(self) -> dict[str, Any] | None:
        return self.__dict__.get("__rune_extra__")

    def __setattr__(self, name: str, value: Any) -> None:
        force_setattr(self, name, value)
        if name.startswith("_"):
            return
        cls = type(self)
        if name not in cls.model_fields:
            return
        current = self.__dict__.get("__rune_fields_set__")
        if current is None:
            force_setattr(self, "__rune_fields_set__", frozenset((name,)))
        elif name not in current:
            force_setattr(self, "__rune_fields_set__", current | {name})

    def __str__(self) -> str:
        return " ".join(f"{name}={getattr(self, name)!r}" for name in type(self).__model_fields__)

    def __iter__(self):
        for name in type(self).__model_fields__:
            yield name, getattr(self, name)

    @classmethod
    def model_validate(
        cls,
        obj: Any,
        *,
        strict: bool | None = None,
        from_attributes: bool | None = None,
    ) -> Self:
        config = cls.model_config

        if strict is None:
            strict = config.get("strict", False)

        if from_attributes is None:
            from_attributes = config.get("from_attributes", False)

        token = _VALIDATING.set(True)

        try:
            result = convert(
                obj,
                type=cls,
                strict=strict,
                from_attributes=from_attributes,
                dec_hook=_model_dec_hook,
            )
        finally:
            _VALIDATING.reset(token)

        return cast(Self, result)

    @classmethod
    def model_validate_json(
        cls,
        data: str | bytes | bytearray,
        *,
        strict: bool | None = None,
    ) -> Self:
        if strict is None:
            strict = cls.model_config.get("strict", False)
        if isinstance(data, str):
            data = data.encode("utf-8")
        elif isinstance(data, bytearray):
            data = bytes(data)
        decoders = _class_cache(cls, "__model_json_decoders__")
        if (decoder := decoders.get(strict)) is None:
            decoder = decoders[strict] = json.Decoder(cls, strict=strict)
        return cast(Self, decoder.decode(data))

    @classmethod
    def model_json_schema(cls) -> dict[str, Any]:
        return json.schema(cls)

    def model_dump(
        self,
        *,
        mode: str = "python",
        include: Any = None,
        exclude: Any = None,
        by_alias: bool = False,
        exclude_unset: bool = False,
        exclude_none: bool = False,
        exclude_defaults: bool = False,
    ) -> dict[str, Any]:
        if mode not in ("python", "json"):
            raise ValueError("mode must be `python` or `json`")

        cls = type(self)
        model_fields = cls.__model_fields__
        fields = tuple(model_fields)
        included = _normalize_field_filter(include, fields)
        excluded = _normalize_field_filter(exclude, fields)
        field_exclude = cls.__model_field_exclude__
        exclude_if = cls.__model_exclude_if__
        aliases = cls.__model_aliases__
        fields_set = self.__dict__.get("__rune_fields_set__") if exclude_unset else None
        output: dict[str, Any] = {}

        for name, info in model_fields.items():
            if included is not None and name not in included:
                continue

            if excluded is not None and name in excluded:
                continue

            if name in field_exclude:
                continue

            if fields_set is not None and name not in fields_set:
                continue

            value = getattr(self, name)

            if exclude_none and value is None:
                continue

            if exclude_defaults and info.default is not NODEFAULT:
                if _is_default(value, info.default):
                    continue

            predicate = exclude_if.get(name)

            if predicate is not None and predicate(value):
                continue

            target_name = aliases.get(name, name) if by_alias else name
            output[target_name] = to_builtins(value)

        extras = self.__dict__.get("__rune_extra__")

        if extras:
            for name, value in extras.items():
                if included is not None and name not in included:
                    continue

                if excluded is not None and name in excluded:
                    continue

                if exclude_none and value is None:
                    continue

                output[name] = to_builtins(value)

        return output

    def model_dump_json(
        self,
        *,
        by_alias: bool = False,
        exclude: Any = None,
        exclude_unset: bool = False,
    ) -> str:
        cls = type(self)
        encoders = _class_cache(cls, "__model_json_encoders__")
        if (encoder := encoders.get(None)) is None:
            encoder = encoders[None] = json.Encoder()

        needs_filtering = (
            by_alias
            or exclude is not None
            or exclude_unset
            or cls.__model_field_exclude__
            or cls.__model_exclude_if__
            or self.__dict__.get("__rune_extra__")
        )
        if needs_filtering:
            return encoder.encode_str(
                self.model_dump(
                    by_alias=by_alias,
                    exclude=exclude,
                    exclude_unset=exclude_unset,
                )
            )
        return encoder.encode_str(self)

    def model_copy(
        self,
        *,
        update: Mapping[str, Any] | None = None,
        deep: bool = False,
    ) -> Self:
        if update is not None and not isinstance(update, Mapping):
            raise TypeError("update must be a mapping")

        result = deepcopy(self) if deep else copy(self)

        if not update:
            return result

        fields = type(self).model_fields
        unknown = set(update) - fields.keys()

        if unknown:
            names = ", ".join(sorted(map(str, unknown)))
            raise ValueError(f"Unknown model field(s): {names}")

        for name, value in update.items():
            force_setattr(result, name, value)

        return result


def _normalize_field_filter(
    value: Any,
    fields: tuple[str, ...],
) -> set[str] | None:
    if value is None:
        return None

    if value is True:
        return set(fields)

    if value is False:
        return set()

    if isinstance(value, Mapping):
        return {name for name, enabled in value.items() if enabled is True and name in fields}

    try:
        result = set(value)
    except TypeError:
        raise TypeError("include/exclude must be a set, frozenset, or mapping") from None

    unknown = result - set(fields)

    if unknown:
        raise ValueError(f"Unknown field(s): {', '.join(map(str, unknown))}")

    return result


def _collect_model_fields(
    bases: tuple[type, ...],
    namespace: dict[str, Any],
) -> tuple[_ModelField, ...]:
    fields = {}

    for base in reversed(bases):
        inherited = getattr(base, "__model_fields__", {})

        for name, info in inherited.items():
            fields[name] = _ModelField(
                name=name,
                info=info.copy(),
            )

    definitions = _collect_field_definitions(
        namespace,
        include_private=False,
        exclude_descriptors=True,
    )

    for definition in definitions:
        name = definition.name
        info = FieldInfo.from_annotation(definition.annotation)
        inherited = fields.get(name)

        if inherited is not None:
            info = inherited.info.copy().merge(info)

        assigned = definition.default if definition.has_default else NODEFAULT

        if isinstance(assigned, FieldInfo):
            info = info.merge(assigned)
        elif isinstance(assigned, _StructField):
            if assigned.default is not NODEFAULT:
                info.default, info.default_factory = assigned.default, NODEFAULT
            elif assigned.default_factory is not NODEFAULT:
                info.default, info.default_factory = NODEFAULT, assigned.default_factory

            if assigned.alias is not None:
                info.alias = assigned.alias
                info._attributes_set |= {"alias"}

            if assigned.exclude is not None:
                info.exclude = assigned.exclude
                info._attributes_set |= {"exclude"}

            if assigned.exclude_if is not None:
                info.exclude_if = assigned.exclude_if
                info._attributes_set |= {"exclude_if"}
        elif assigned is not NODEFAULT:
            if info.default is not NODEFAULT or info.default_factory is not NODEFAULT:
                raise TypeError(f"Field {name!r} has multiple default definitions")

            info.default = assigned
            info._attributes_set |= {"default"}

        if info.default is not NODEFAULT and info.default_factory is not NODEFAULT:
            raise TypeError(f"Field {name!r} cannot define both default and default_factory")

        fields[name] = _ModelField(name=name, info=info)

    return tuple(fields.values())
