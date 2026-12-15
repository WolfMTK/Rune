from collections.abc import Mapping
from copy import copy, deepcopy
from inspect import Signature
from types import MemberDescriptorType
from typing import (
    Annotated,
    Any,
    ClassVar,
    Self,
    cast,
    get_args,
    get_origin,
    get_type_hints,
)

from rune import json, to_builtins
from rune._builder import (
    _DEFAULT_MODEL_CONFIG,
    _ModelClassBuilder,
)
from rune._conversion import _BUILTIN_SCALARS
from rune._sentinel import MISSING as _MISSING
from rune._sentinel import NODEFAULT
from rune.exceptions import ValidationError
from rune.fields import (
    FieldInfo,
    _build_signature,
    _normalize_field_filter,
)
from rune.meta import Meta
from rune.rune import _ModelValidator, convert, force_setattr
from rune.struct import (
    StructConfig,
    _is_default,
    _self_namespace,
    _StructMethods,
)
from rune.validators import AfterValidator, _meta_error_detail


def _initialize_private_attributes(instance: Any) -> None:
    private_attributes = type(instance).__model_private_attributes__
    if not private_attributes:
        return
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


def _apply_after_validator(
    validator: AfterValidator, value: Any, original_value: Any, name: str
) -> Any:
    try:
        return validator(value)
    except ValidationError as exc:
        exc._prepend_location(name)
        raise
    except (ValueError, TypeError) as exc:
        message = str(exc)
        detail = {
            "type": "value_error",
            "loc": (name,),
            "msg": message,
            "input": original_value,
        }
        raise ValidationError(message, details=[detail]) from exc


def _apply_field_constraints(
    metadata: Meta,
    annotation: Any,
    value: Any,
    original_value: Any,
    name: str,
    strict: bool,
) -> Any:
    try:
        return convert(
            value,
            type=Annotated[annotation, metadata],
            strict=strict,
            dec_hook=_model_dec_hook,
        )
    except ValidationError as exc:
        detail = _meta_error_detail(value, original_value, name, metadata)
        if detail is not None:
            raise ValidationError(detail["msg"], details=[detail]) from None
        exc._prepend_location(name)
        raise


def _class_cache(cls: type, name: str) -> dict[Any, Any]:
    if (cache := cls.__dict__.get(name)) is None:
        cache = {}
        type.__setattr__(cls, name, cache)
    return cache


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
        if not args:
            return cls.model_validate(kwargs)
        positional = cls.__match_args__
        details = []
        for index, value in enumerate(args):
            if index >= len(positional):
                details.append(
                    {
                        "type": "unexpected_positional_argument",
                        "loc": (index,),
                        "msg": "Unexpected positional argument",
                        "input": value,
                    }
                )
                continue
            name = positional[index]
            if name in kwargs or cls.__model_aliases__.get(name) in kwargs:
                details.append(
                    {
                        "type": "multiple_argument_values",
                        "loc": (name,),
                        "msg": "Multiple values for argument",
                        "input": value,
                    }
                )
                continue
            kwargs[name] = value
        if details:
            raise ValidationError(details[0]["msg"], details)
        return cls.model_validate(kwargs)

    def __getattribute__(cls, name: str) -> Any:
        if name.startswith("_") or not type.__getattribute__(cls, "__dict__").get(
            "__rune_class_ready__", False
        ):
            return type.__getattribute__(cls, name)

        if name not in type.__getattribute__(cls, "__model_fields__"):
            return type.__getattribute__(cls, name)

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

        return type.__getattribute__(cls, name)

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

    def __rune_field_types__(cls):
        fields = cls.__model_fields__
        try:
            hints = get_type_hints(cls, include_extras=True)
        except NameError:
            hints = get_type_hints(cls, localns=_self_namespace(cls), include_extras=True)
        pairs = []
        for name in cls.__struct_fields__:
            annotation = hints.get(name, fields[name].annotation)
            if get_origin(annotation) is Annotated:
                annotation = get_args(annotation)[0]
            pairs.append((name, annotation))
        return tuple(pairs)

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
        supplied = self.__dict__.get("__rune_fields_set__")
        return supplied if supplied is not None else frozenset(type(self).__model_fields__)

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

        if not isinstance(obj, dict) and isinstance(obj, Mapping):
            obj = dict(obj)
        validators = _class_cache(cls, "__model_validators__")
        if (validator := validators.get(strict)) is None:
            validator = validators[strict] = _ModelValidator(cls, strict, _model_dec_hook)
        result = validator(obj, from_attributes)
        if not isinstance(obj, dict):
            cls.__rune_validate_fields__(result, strict)
        return cast(Self, result)

    @classmethod
    def __rune_prepare_input__(
        cls, obj: dict[str, Any]
    ) -> tuple[dict[str, Any], frozenset[str], dict[str, Any]]:
        fields = cls.__model_fields__
        if type(obj) is dict and cls.__model_simple_input__:
            supplied = frozenset(obj)
            if cls.__model_required__ <= supplied <= fields.keys():
                return obj.copy(), supplied, {}
        values = dict(obj)

        for name, alias in cls.__model_aliases__.items():
            if alias in values:
                values.setdefault(name, values.pop(alias))

        config = cls.__struct_config__
        record = {}
        supplied = set()

        for name, key in zip(cls.__struct_fields__, cls.__struct_encode_fields__, strict=True):
            if name in values:
                record[key] = values.pop(name)
            elif key in values:
                record[key] = values.pop(key)
            else:
                continue

            supplied.add(name)

        if config.tag_field is not None and config.tag_field in values:
            record[config.tag_field] = values.pop(config.tag_field)

        details = [
            {"type": "missing", "loc": (name,), "msg": "Field required", "input": obj}
            for name, info in fields.items()
            if info.is_required and name not in supplied
        ]
        extra_mode = cls.model_config.get(
            "extra", "forbid" if config.forbid_unknown_fields else "ignore"
        )

        if extra_mode == "forbid":
            details.extend(
                {
                    "type": "extra_forbidden",
                    "loc": (key,),
                    "msg": "Extra inputs are not permitted",
                    "input": value,
                }
                for key, value in values.items()
            )

        if details:
            raise ValidationError(
                f"{len(details)} validation error(s) for {cls.__name__}: {details[0]['msg']}",
                details,
            )

        return record, frozenset(supplied), values if extra_mode == "allow" else {}

    @classmethod
    def __rune_validate_fields__(cls, result: Self, strict: bool) -> None:
        _initialize_private_attributes(result)

        for name, info in cls.__model_fields__.items():
            if not info.metadata:
                continue
            value = getattr(result, name)
            original_value = value

            for metadata in info.metadata:
                if isinstance(metadata, AfterValidator):
                    value = _apply_after_validator(metadata, value, original_value, name)
                elif isinstance(metadata, Meta):
                    value = _apply_field_constraints(
                        metadata, info.annotation, value, original_value, name, strict
                    )

            force_setattr(result, name, value)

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
        fields = cls.__model_layout_fields__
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
            output[target_name] = (
                value if value is None or type(value) in _BUILTIN_SCALARS else to_builtins(value)
            )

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
