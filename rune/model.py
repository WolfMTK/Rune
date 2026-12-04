from collections.abc import Mapping
from contextvars import ContextVar
from copy import copy, deepcopy
from inspect import Parameter, Signature
from types import MappingProxyType
from typing import Any, ClassVar, Self, cast

from rune import json
from rune._conversion import to_builtins
from rune._fields import _namespace_annotations
from rune.field import FieldInfo
from rune.rune import _struct_finalize, _StructMixin, convert, force_setattr
from rune.struct import (
    _ROOT_CONFIG,
    NODEFAULT,
    StructConfig,
    _Builder,
    _DefaultFactory,
    _Options,
    _resolve_tag,
    _struct_field_types,
    _StructMethods,
)

_VALIDATING: ContextVar[bool] = ContextVar("_rune_model_validating", default=False)


class BaseModelMeta(type):
    _root: ClassVar[type]

    def __new__(
        mcls,
        name: str,
        bases: tuple[type, ...],
        namespace: dict[str, Any],
        **struct_options: Any,
    ) -> Any:
        if namespace.pop("__rune_model_root__", False):
            return mcls._create_root(name, bases, namespace)

        BaseModelMeta._validate_namespace(namespace)
        bases = mcls._prepare_bases(bases)
        original_order = mcls._prepare_namespace(bases, namespace)
        builder = _Builder(dict(namespace))

        for base in reversed(bases):
            builder.collect_base(base)

        inherited_order = tuple(builder.defaults)
        builder.collect_fields(bool(struct_options.pop("kw_only", False)))
        fields, defaults, positional = builder.construct_fields()
        encode_fields = builder.construct_encode_fields(fields)
        dict_, flags, options, wants_hash_cache, weakref = BaseModelMeta._build_options(
            builder, struct_options
        )
        builder.construct_slots(weakref, dict_, wants_hash_cache)
        cls = type.__new__(mcls, name, bases, builder.namespace)
        mcls._finalize_class(
            cls,
            builder,
            options,
            flags,
            fields,
            defaults,
            encode_fields,
            positional,
        )
        mcls._register_model_fields(
            cls,
            fields,
            defaults,
            inherited_order,
            original_order,
        )
        return cls

    @staticmethod
    def _register_model_fields(
        cls: type,
        fields: tuple[Any, ...],
        defaults: tuple[Any, ...],
        inherited_order: tuple[set, ...],
        original_order: tuple[str, ...],
    ) -> None:
        resolved_types = dict(_struct_field_types(cls))
        field_order = list(inherited_order)
        field_order.extend(
            name for name in original_order
            if name in fields and name not in inherited_order
        )
        field_indexes = {name: index for index, name in enumerate(fields)}
        first_default = len(fields) - len(defaults)
        model_fields = {}
        for field_name in field_order:
            index = field_indexes[field_name]
            default = NODEFAULT
            default_factory = NODEFAULT
            if index >= first_default:
                value = defaults[index - first_default]
                if isinstance(value, _DefaultFactory):
                    defautl_factory = value.factory
                else:
                    default = value
            model_fields[field_name] = FieldInfo(
                annotation=resolved_types.get(field_name, Any),
                default=default,
                default_factory=default_factory,
            )
        type.__setattr__(cls, "__model_fields__", MappingProxyType(model_fields))
    
    @staticmethod
    def _finalize_class(
        cls: type,
        builder: _Builder,
        options: _Options,
        flags: dict[str, Any],
        fields: tuple[str, ...],
        defaults: tuple[Any, ...],
        encode_fields: tuple[str, ...],
        positional: int,
    ) -> None:
        tag_value, resolved_tag_field = _resolve_tag(cls, options, encode_fields)
        config = StructConfig(
            tag=tag_value,
            tag_field=resolved_tag_field,
            weakref=cls.__weakrefoffset__ != 0,
            dict=cls.__dictoffset__ != 0,
            cache_hash=options.cache_hash,
            **flags,
        )
        type.__setattr__(cls, "__rune_options__", options)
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
        builder: _Builder, struct_options: dict[str, Any]
    ) -> tuple[Any, dict[Any, Any | Any], Any, bool, Any]:
        weakref = struct_options.pop("weakref", None)
        dict_ = struct_options.pop("dict", None)
        cache_hash = struct_options.pop("cache_hash", None)

        allowed_options = {
            "tag",
            "tag_field",
            "rename",
            "omit_defaults",
            "forbid_unknown_fields",
            "frozen",
            "eq",
            "order",
            "repr_omit_defaults",
            "array_like",
            "gc",
        }

        if unknown := struct_options.keys() - allowed_options:
            key = next(iter(unknown))
            raise TypeError(f"Unexpected class keyword argument: {key!r}")

        options = builder.options

        for key in ("tag", "tag_field", "rename"):
            if key in struct_options:
                setattr(options, key, struct_options[key])

        options.flags.update({
            key: bool(value)
            for key, value in struct_options.items()
            if key in options.flags and value is not None
        })
        flags = {
            key: getattr(_ROOT_CONFIG, key) if value is None else value
            for key, value in options.flags.items()
        }
        wants_hash_cache = (
            bool(cache_hash) if cache_hash is not None else builder.has_hash_slot
        )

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
        return dict_, flags, options, wants_hash_cache, weakref

    @staticmethod
    def _prepare_namespace(bases: tuple[type, ...], namespace: dict[str, Any]) -> tuple[str, ...]:
        config: dict[str, Any] = {}

        for base in reversed(bases):
            base_config = getattr(base, "model_config", None)
            if isinstance(base_config, Mapping):
                config.update(base_config)

        if not isinstance(owner_config := namespace.get("model_config", {}), Mapping):
            raise TypeError("model_config must be a mapping")

        config.update(owner_config)
        namespace["model_config"] = config
        annotations = _namespace_annotations(namespace)
        original_order = tuple(annotations)
        namespace["__annotations__"] = dict(
            sorted(
                annotations.items(),
                key=lambda item: item[0] in namespace,
            )
        )
        return original_order

    def __call__(self, *args: Any, **kwargs: Any) -> Any:
        if _VALIDATING.get():
            return super().__call__(*args, **kwargs)
        bound = self.__signature__.bind_partial(*args, **kwargs)
        return self.model_validate(bound.arguments)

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
        mcls,
        name: str,
        bases: tuple[type, ...],
        namespace: dict[str, Any],
    ):
        cls = type.__new__(mcls, name, bases, namespace)

        type.__setattr__(cls, "__rune_options__", _Options())
        type.__setattr__(cls, "__rune_config__", _ROOT_CONFIG)
        type.__setattr__(cls, "__rune_positional__", 0)

        _struct_finalize(cls, (), (), (), 0, _ROOT_CONFIG)

        type.__setattr__(cls, "__model_fields__", MappingProxyType({}))

        mcls._root = cls
        return cls

    @staticmethod
    def _validate_namespace(namespace: dict[str, Any]):
        for attribute in ("__init__", "__new__", "__slots__"):
            if attribute in namespace:
                raise TypeError(f"BaseModel types cannot define {attribute}")

    @property
    def model_fields(cls) -> Mapping[str, FieldInfo]:
        return cls.__model_fields__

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
        return cls.__struct_fields__[: cls.__dict__["__rune_positional__"]]

    @property
    def __signature__(cls) -> Signature:
        fields = cls.__struct_fields__
        defaults = cls.__struct_defaults__
        positional = cls.__dict__["__rune_positional__"]
        types = dict(_struct_field_types(cls))
        first_default = len(fields) - len(defaults)
        parameters = []
        for index, field_name in enumerate(fields):
            default = defaults[index - first_default] if index >= first_default else NODEFAULT
            if type(default) is _DefaultFactory:
                default = default.factory()
            kind = Parameter.POSITIONAL_OR_KEYWORD if index < positional else Parameter.KEYWORD_ONLY
            parameters.append(
                Parameter(
                    field_name,
                    kind,
                    default=Parameter.empty if default is NODEFAULT else default,
                    annotation=types.get(field_name, Parameter.empty),
                )
            )
        return Signature(parameters)


class BaseModel(_StructMixin, _StructMethods, metaclass=BaseModelMeta):
    __rune_model_root__ = True
    model_config: ClassVar[dict[str, Any]] = {
        "strict": False,
        "from_attributes": False,
    }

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
            return cast(
                Self,
                convert(
                    obj,
                    type=cls,
                    strict=strict,
                    from_attributes=from_attributes,
                ),
            )
        finally:
            _VALIDATING.reset(token)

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
        decoders = cls.__dict__.get("__model_json_decoders__")
        if decoders is None:
            decoders = {}
            type.__setattr__(cls, "__model_json_decoders__", decoders)
        decoder = decoders.get(strict)
        if decoder is None:
            decoder = json.Decoder(cls, strict=strict)
            decoders[strict] = decoder
        return cast(Self, decoder.decode(data))

    @classmethod
    def model_json_schema(cls) -> dict[str, Any]:
        return json.schema(cls)

    def model_dump(
        self,
        *,
        mode: str = "python",
    ) -> dict[str, Any]:
        if mode not in ("python", "json"):
            raise ValueError("mode must be `python` or `json`")

        result = to_builtins(self)

        if not isinstance(result, dict):
            raise TypeError(
                f"Expected a mapping when dumping {type(self).__name__}, "
                f"got {type(result).__name__}"
            )

        return result

    def model_dump_json(self) -> str:
        cls = type(self)
        encoder = cls.__dict__.get("__model_json_encoder__")

        if encoder is None:
            encoder = json.Encoder()
            type.__setattr__(cls, "__model_json_encoder__", encoder)
        return encoder.encode_str(self)

    def model_copy(
        self,
        *,
        update: Mapping[str, Any] | None = None,
        deep: bool = False,
    ) -> Self:
        result = deepcopy(self) if deep else copy(self)

        if update is not None:
            unknown = update.keys() - type(self).model_fields.keys()

            if unknown:
                names = ", ".join(sorted(map(str, unknown)))
                raise ValueError(f"Unknown model field(s): {names}")

            for name, value in update.items():
                force_setattr(result, name, value)

        return result
