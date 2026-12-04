from collections.abc import Mapping
from contextvars import ContextVar
from copy import copy, deepcopy
from types import MappingProxyType
from typing import Any, Self, cast

from rune import json
from rune._conversion import to_builtins
from rune._fields import _namespace_annotations
from rune.adapter import TypeAdapter
from rune.field import FieldInfo
from rune.rune import convert, force_setattr
from rune.struct import NODEFAULT, Struct, StructMeta, _DefaultFactory, _struct_field_types

_VALIDATING: ContextVar[bool] = ContextVar("_rune_model_validating", default=False)


# TODO: Move to the meta module once the circular import is removed
class BaseModelMeta(StructMeta):
    def __new__(
        cls,
        name: str,
        bases: tuple[type, ...],
        namespace: dict[str, Any],
        **struct_options: Any,
    ) -> Any:
        config = {}

        for base in reversed(bases):
            base_config = getattr(base, "model_config", None)
            if isinstance(base_config, Mapping):
                config.update(base_config)

        owner_config = namespace.get("model_config", {})

        if not isinstance(owner_config, Mapping):
            raise TypeError("model_config must be a mapping")

        config.update(owner_config)
        namespace["model_config"] = config
        annotations = _namespace_annotations(namespace)
        original_order = tuple(annotations)
        required = {}
        optional = {}

        for field_name, annotation in annotations.items():
            if field_name not in namespace:
                required[field_name] = annotation
            else:
                optional[field_name] = annotation

        namespace["__annotations__"] = {
            **required,
            **optional,
        }
        _cls = super().__new__(
            cls,
            name,
            bases,
            namespace,
            **struct_options,
        )
        fields = _cls.__struct_fields__
        struct_defaults = _cls.__struct_defaults__
        annotations = dict(_struct_field_types(_cls))
        first_default = len(fields) - len(struct_defaults)
        defaults_name = {}

        for index, field_name in enumerate(fields):
            if index >= first_default:
                defaults_name[field_name] = struct_defaults[index - first_default]

        model_fields = {}

        for field_name in original_order:
            default = NODEFAULT
            default_factory = NODEFAULT

            if field_name in defaults_name:
                value = defaults_name[field_name]

                if isinstance(value, _DefaultFactory):
                    default_factory = value.factory
                else:
                    default = value

            model_fields[field_name] = FieldInfo(
                annotation=annotations.get(field_name, Any),
                default=default,
                default_factory=default_factory,
            )

        type.__setattr__(
            _cls,
            "__model_fields__",
            MappingProxyType(model_fields),
        )
        return _cls

    def __call__(self, *args: Any, **kwargs: Any) -> Any:
        if _VALIDATING.get():
            return super().__call__(*args, **kwargs)

        bound = self.__signature__.bind_partial(*args, **kwargs)
        return self.model_validate(bound.arguments)

    @property
    def model_fields(cls) -> Mapping[str, FieldInfo]:
        return cls.__model_fields__


# TODO: Remove Struct completely once the functionality ot he base model has been implemented
class BaseModel(Struct, metaclass=BaseModelMeta):
    model_config = {  # noqa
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
        return TypeAdapter(cls).validate_json(data, strict=strict)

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
        return json.encode(self).decode("utf-8")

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
