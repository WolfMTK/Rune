from collections.abc import Mapping
from inspect import Parameter, Signature
from types import UnionType
from typing import Annotated, Any, Self, Union, cast, get_args, get_origin

from rune._fields import (
    FieldDefinition,
)
from rune._sentinel import NODEFAULT
from rune.meta import Meta
from rune.struct import (
    Field as _StructField,
)

__all__ = (
    "Field",
    "FieldInfo",
)


class FieldInfo:
    __slots__ = (
        "_attributes_set",
        "alias",
        "annotation",
        "default",
        "default_factory",
        "description",
        "examples",
        "exclude",
        "exclude_if",
        "metadata",
        "repr",
        "serialization_alias",
        "title",
        "validation_alias",
    )

    def __init__(
        self,
        *,
        annotation: Any = Any,
        default: Any = NODEFAULT,
        default_factory: Any = NODEFAULT,
        alias: str | None = None,
        validation_alias: Any = None,
        serialization_alias: str | None = None,
        title: str | None = None,
        description: str | None = None,
        examples: tuple[Any, ...] | list[Any] | None = None,
        exclude: bool | None = None,
        exclude_if: Any = None,
        repr: bool = True,
    ) -> None:
        if default is not NODEFAULT and default_factory is not NODEFAULT:
            raise TypeError("cannot specify both default and default_factory")

        if default_factory is not NODEFAULT and not callable(default_factory):
            raise TypeError("default_factory must be callable")

        for name, value in (
            ("alias", alias),
            ("serialization_alias", serialization_alias),
            ("title", title),
            ("description", description),
        ):
            if value is not None and not isinstance(value, str):
                raise TypeError(f"{name} must be a str or None")

        self.repr = repr
        self.exclude = exclude
        self.exclude_if = exclude_if
        self.examples = examples
        self.description = description
        self.title = title
        self.serialization_alias = serialization_alias
        self.validation_alias = validation_alias
        self.alias = alias
        self.default_factory = default_factory
        self.default = default
        self.annotation = annotation
        self.metadata: list[Any] = []
        self._attributes_set = frozenset(
            name
            for name, value in (
                ("default", default),
                ("default_factory", default_factory),
                ("alias", alias),
                ("validation_alias", validation_alias),
                ("serialization_alias", serialization_alias),
                ("title", title),
                ("description", description),
                ("examples", examples),
                ("exclude", exclude),
                ("exclude_if", exclude_if),
                ("repr", repr),
            )
            if (
                value is not NODEFAULT
                if name in {"default", "default_factory"}
                else value is not None
            )
        )

    def __repr__(self) -> str:
        parts = [
            f"annotation={self._format_annotation()}",
            f"required={self.is_required}",
        ]

        if self.default is not NODEFAULT:
            parts.append(f"default={self.default!r}")
        elif self.default_factory is not NODEFAULT:
            factory = getattr(self.default_factory, "__name__", None)
            parts.append(f"default_factory={factory or repr(self.default_factory)}")

        return f"FieldInfo({', '.join(parts)})"

    @classmethod
    def from_field(cls, default: Any = NODEFAULT, **kwargs: Any) -> Self:
        if "annotation" in kwargs:
            raise TypeError('"annotation" is not permitted as a Field keyword argument')

        return cls(default=default, **kwargs)

    @classmethod
    def from_annotation(
        cls,
        annotation: Any,
        default: Any = NODEFAULT,
    ) -> Self:
        metadata: list[Any] = []

        while get_origin(annotation) is Annotated:
            args = get_args(annotation)
            annotation = args[0]
            metadata.extend(args[1:])

        annotated_defaults = sum(
            isinstance(item, cls) and bool({"default", "default_factory"} & item._attributes_set)
            for item in metadata
        )
        assigned_default = isinstance(default, cls) and bool(
            {"default", "default_factory"} & default._attributes_set
        )

        if annotated_defaults > 1 or (annotated_defaults and assigned_default):
            raise TypeError("Field default is specified more than once")

        if isinstance(default, cls):
            metadata.append(default)
        elif default is not NODEFAULT:
            if annotated_defaults:
                raise TypeError("Field default is specified more than once")
            metadata.append(cls(default=default))

        result = cls._construct(metadata, annotation=annotation)

        if result.default is not NODEFAULT and result.default_factory is not NODEFAULT:
            raise TypeError("cannot specify both default and default_factory")
        return result

    @classmethod
    def _construct(
        cls,
        metadata: list[Any],
        **attr_overrides: Any,
    ) -> Self:
        merged_metadata = []
        merged_attributes = {}

        for item in metadata:
            if isinstance(item, cls):
                attributes = item._attributes_set

                if "default" in attributes:
                    merged_attributes.pop("default_factory", None)
                elif "default_factory" in attributes:
                    merged_attributes.pop("default", None)

                merged_attributes.update((name, getattr(item, name)) for name in attributes)
                merged_metadata.extend(item.metadata)
            else:
                merged_metadata.append(item)

        if "default" in attr_overrides:
            merged_attributes.pop("default_factory", None)
        elif "default_factory" in attr_overrides:
            merged_attributes.pop("default", None)

        merged_attributes.update(attr_overrides)
        result = cls(**merged_attributes)
        result.metadata = merged_metadata
        return result

    @property
    def is_required(self) -> bool:
        return self.default is NODEFAULT and self.default_factory is NODEFAULT

    def get_default(self, *, call_factory: bool = False) -> Any:
        if self.default is not NODEFAULT:
            return self.default

        if self.default_factory is not NODEFAULT:
            return self.default_factory() if call_factory else NODEFAULT

        return NODEFAULT

    def copy(self) -> Self:
        result = type(self)(
            annotation=self.annotation,
            default=self.default,
            default_factory=self.default_factory,
            alias=self.alias,
            validation_alias=self.validation_alias,
            serialization_alias=self.serialization_alias,
            title=self.title,
            description=self.description,
            examples=self.examples,
            exclude=self.exclude,
            exclude_if=self.exclude_if,
            repr=self.repr,
        )
        result.metadata = list(self.metadata)
        result._attributes_set = self._attributes_set
        return cast(Self, result)

    def _format_annotation(self) -> str:
        annotation = self.annotation
        origin = get_origin(annotation)

        if origin in (Union, UnionType):
            arguments = ", ".join(
                getattr(arg, "__name__", repr(arg)) for arg in get_args(annotation)
            )
            return f"Union[{arguments}]"

        return getattr(annotation, "__name__", repr(annotation))


class Field(FieldInfo):
    __slots__ = ()

    def __new__(
        cls,
        default: Any = NODEFAULT,
        *,
        gt: int | float | None = None,
        ge: int | float | None = None,
        lt: int | float | None = None,
        le: int | float | None = None,
        multiple_of: int | float | None = None,
        min_length: int | None = None,
        max_length: int | None = None,
        pattern: str | None = None,
        **kwargs: Any,
    ) -> FieldInfo:
        constraints = {
            "gt": gt,
            "ge": ge,
            "lt": lt,
            "le": le,
            "multiple_of": multiple_of,
            "min_length": min_length,
            "max_length": max_length,
            "pattern": pattern,
        }

        field_info = FieldInfo.from_field(default, **kwargs)

        if any(value is not None for value in constraints.values()):
            field_info.metadata.append(Meta(**constraints))

        return field_info


def _collect_model_fields(
    bases: tuple[type, ...],
    definitions: tuple[FieldDefinition, ...],
) -> dict[str, FieldInfo]:
    fields: dict[str, FieldInfo] = {}

    for base in reversed(bases):
        inherited = base.__dict__.get("__model_fields__", {})

        for name in base.__dict__.get("__rune_model_local_fields__", ()):
            fields[name] = inherited[name].copy()

    for definition in definitions:
        name = definition.name
        assigned = definition.default if definition.has_default else NODEFAULT

        if isinstance(assigned, _StructField):
            assigned = FieldInfo(
                default=assigned.default,
                default_factory=assigned.default_factory,
                alias=assigned.alias,
                exclude=assigned.exclude,
                exclude_if=assigned.exclude_if,
            )

        declared = FieldInfo.from_annotation(definition.annotation, assigned)

        if declared.default is not NODEFAULT and declared.default_factory is not NODEFAULT:
            raise TypeError(f"Field {name!r} cannot define both default and default_factory")

        inherited = fields.get(name)

        if inherited is not None:
            info = FieldInfo._construct(
                [inherited, declared],
                annotation=declared.annotation,
            )
        else:
            info = declared

        fields[name] = info

    return fields


class _FactoryDefault:
    __slots__ = ()

    def __repr__(self) -> str:
        return "<factory>"


_FACTORY_DEFAULT = _FactoryDefault()


def _build_signature(cls: type) -> Signature:
    return _build_model_signature(
        cls.__model_fields__,
        cls.__model_layout_fields__,
        cls.__model_layout_positional__,
    )


def _build_model_signature(
    model_fields: Mapping[str, FieldInfo],
    layout_fields: tuple[str, ...],
    positional_count: int,
) -> Signature:
    parameters = []

    for index, name in enumerate(layout_fields):
        info = model_fields[name]
        if info.default is not NODEFAULT:
            default = info.default
        elif info.default_factory is not NODEFAULT:
            default = _FACTORY_DEFAULT
        else:
            default = Parameter.empty

        kind = (
            Parameter.POSITIONAL_OR_KEYWORD if index < positional_count else Parameter.KEYWORD_ONLY
        )
        parameters.append(
            Parameter(
                name,
                kind,
                default=default,
                annotation=info.annotation,
            )
        )

    return Signature(parameters)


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


def _is_computed_field(value: Any) -> bool:
    info = getattr(value, "decorator_info", None)
    return info is not None and type(info).__name__ == "ComputedFieldInfo"
