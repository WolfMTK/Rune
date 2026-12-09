from collections.abc import Mapping
from contextvars import ContextVar
from copy import copy, deepcopy
from inspect import Signature
from types import MemberDescriptorType
from typing import (
    Annotated,
    Any,
    ClassVar,
    Self,
    cast,
)

from rune import json, to_builtins
from rune._builder import (
    _DEFAULT_MODEL_CONFIG,
    _ModelClassBuilder,
)
from rune._sentinel import MISSING as _MISSING
from rune._sentinel import NODEFAULT
from rune.exceptions import ValidationError
from rune.fields import (
    FieldInfo,
    _build_signature,
    _normalize_field_filter,
)
from rune.meta import Meta
from rune.rune import convert, force_setattr
from rune.struct import (
    StructConfig,
    _is_default,
    _StructMethods,
)
from rune.validators import AfterValidator, _meta_error_detail

_VALIDATING: ContextVar[bool] = ContextVar("_rune_model_validating", default=False)


def _initialize_private_attributes(instance: Any) -> None:
    private_attributes = type(instance).__model_private_attributes__
    private_values = instance.__dict__.setdefault(
        "__rune_private__",
        {},
    )

    for name, private_attr in private_attributes.items():
        if name in private_values:
            continue

        factory = private_attr.default_factory

        if factory is not None:
            private_values[name] = factory()
            continue

        default = private_attr.default

        if default is NODEFAULT:
            continue

        private_values[name] = deepcopy(default)


def _model_dec_hook(target: Any, value: Any) -> Any:
    if isinstance(target, type) and not isinstance(value, target):
        return target(value)
    return value


def _class_cache(cls: type, name: str) -> dict[Any, Any]:
    if (cache := cls.__dict__.get(name)) is None:
        cache = {}
        type.__setattr__(cls, name, cache)
    return cache


# TODO: Move to the meta module and create an abstract class for typing
class BaseModelMeta(type):
    _root: ClassVar[type]

    def __new__(
        cls,
        name: str,
        bases: tuple[type, ...],
        namespace: dict[str, Any],
        **struct_options: Any,
    ) -> Any:
        return _ModelClassBuilder(
            metaclass=cls,
            new_class=super().__new__,
            name=name,
            bases=bases,
            namespace=namespace,
            struct_options=struct_options,
        ).build()

    def __call__(cls, *args: Any, **kwargs: Any) -> Any:
        if _VALIDATING.get():
            return super().__call__(*args, **kwargs)

        model_fields: Mapping[str, FieldInfo] = cls.__model_fields__

        for name, alias in cls.__model_aliases__.items():
            if alias in kwargs:
                kwargs.setdefault(name, kwargs.pop(alias))

        extras = {key: kwargs.pop(key) for key in tuple(kwargs) if key not in model_fields}
        arguments = dict(cls.__signature__.bind_partial(*args, **kwargs).arguments)

        details = [
            {
                "type": "missing",
                "loc": (name,),
                "msg": "Field required",
                "input": arguments,
            }
            for name, info in model_fields.items()
            if info.is_required and name not in arguments
        ]

        if details:
            raise ValidationError(
                f"{len(details)} validation error(s) for {cls.__name__}",
                details=details,
            )

        instance = cls.model_validate(arguments)
        force_setattr(instance, "__rune_fields_set__", frozenset(arguments))

        if extras:
            extra_mode = cls.model_config.get("extra", "ignore") or "ignore"

            if extra_mode == "forbid":
                raise ValidationError(
                    f"Extra inputs are not permitted: {', '.join(map(repr, extras))}"
                )

            if extra_mode == "allow":
                force_setattr(instance, "__rune_extra__", extras)

        return instance

    def __getattribute__(cls, name: str) -> Any:
        if not type.__getattribute__(cls, "__dict__").get("__rune_class_ready__", False):
            return super().__getattribute__(name)

        mro = type.__getattribute__(cls, "__mro__")
        value = next(
            (
                attributes[name]
                for base in mro
                if name
                in (
                    attributes := type.__getattribute__(base, "__dict__").get(
                        "__rune_class_attributes__", {}
                    )
                )
            ),
            _MISSING,
        )

        if value is not _MISSING:
            return value

        if any(
            name in type.__getattribute__(base, "__dict__").get("__rune_model_local_fields__", ())
            for base in mro
        ):
            raise AttributeError(name)

        return super().__getattribute__(name)

    def __setattr__(cls, name: str, value: Any) -> None:
        if not type.__getattribute__(cls, "__dict__").get(
            "__rune_class_ready__", False
        ) or name not in getattr(cls, "__model_fields__", ()):
            return super().__setattr__(name, value)

        if not any(
            isinstance(namespace.get(name), MemberDescriptorType)
            for base in type.__getattribute__(cls, "__mro__")
            if (namespace := type.__getattribute__(base, "__dict__"))
        ):
            return super().__setattr__(name, value)

        namespace = type.__getattribute__(cls, "__dict__")
        class_attributes = namespace.get("__rune_class_attributes__")

        if class_attributes is None:
            class_attributes = {}
            type.__setattr__(cls, "__rune_class_attributes__", class_attributes)

        class_attributes[name] = value

    @property
    def model_fields(cls) -> Mapping[str, FieldInfo]:
        return cls.__model_fields__

    @property
    def model_computed_fields(cls) -> tuple[str, ...]:
        return cls.__model_computed_fields__

    @property
    def __struct_fields__(cls) -> tuple[str, ...]:
        return cls.__dict__["__rune_model__"].fields

    @property
    def __struct_encode_fields__(cls) -> tuple[str, ...]:
        return cls.__dict__["__rune_model__"].encode_fields

    @property
    def __struct_defaults__(cls) -> tuple[Any, ...]:
        return cls.__dict__["__rune_model__"].defaults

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


class BaseModel(_StructMethods, metaclass=BaseModelMeta):
    __rune_model_root__ = True
    model_config: ClassVar[dict[str, Any]] = _DEFAULT_MODEL_CONFIG.copy()

    @classmethod
    def __rune_init_subclass__(cls, **kwargs: Any) -> None:
        pass

    @property
    def model_fields_set(self) -> frozenset[str]:
        return self.__dict__.get("__rune_fields_set__", frozenset(type(self).model_fields))

    @property
    def model_extra(self) -> dict[str, Any] | None:
        return self.__dict__.get("__rune_extra__")

    def __setattr__(self, name: str, value: Any) -> None:
        if name.startswith("_") and not name.startswith("__"):
            private_values = self.__dict__.setdefault("__rune_private__", {})
            private_values[name] = value
            return

        force_setattr(self, name, value)

        cls = type(self)

        if name not in cls.model_fields:
            return

        current = self.__dict__.get("__rune_fields_set__")

        if current is None:
            force_setattr(self, "__rune_fields_set__", frozenset((name,)))
        elif name not in current:
            force_setattr(self, "__rune_fields_set__", current | {name})

    def __getattribute__(self, name: str) -> Any:
        try:
            return object.__getattribute__(self, name)
        except AttributeError:
            private_values = object.__getattribute__(self, "__dict__").get("__rune_private__")

            if private_values is not None and name in private_values:
                return private_values[name]

            raise

    def __str__(self) -> str:
        return " ".join(f"{name}={getattr(self, name)!r}" for name in type(self).__model_fields__)

    def __iter__(self):
        for name in type(self).__model_fields__:
            yield name, getattr(self, name)

    def __rich_repr__(self):
        for name in type(self).model_fields:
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

            _initialize_private_attributes(result)

            for name, info in cls.model_fields.items():
                value = getattr(result, name)
                original_value = value

                for metadata in info.metadata:
                    if isinstance(metadata, AfterValidator):
                        value = metadata(value)

                    elif isinstance(metadata, Meta):
                        try:
                            value = convert(
                                value,
                                type=Annotated[info.annotation, metadata],
                                strict=strict,
                                dec_hook=_model_dec_hook,
                            )
                        except ValidationError:
                            detail = _meta_error_detail(
                                value,
                                original_value,
                                name,
                                metadata,
                            )

                            if detail is None:
                                raise

                            raise ValidationError(
                                detail["msg"],
                                details=[detail],
                            ) from None

                force_setattr(result, name, value)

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
        unknown = [name for name in update if name not in fields]

        if unknown:
            names = ", ".join(sorted(map(str, unknown)))
            raise ValueError(f"Unknown model field(s): {names}")

        for name, value in update.items():
            force_setattr(result, name, value)

        return result
