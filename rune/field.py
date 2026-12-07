from typing import Annotated, Any, Self, cast, get_args, get_origin

from rune._sentinel import NODEFAULT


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
            raise TypeError("Cannot set both `default` and `default_factory`")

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
        self.metadata: tuple[Any, ...] = ()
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
        annotation = getattr(self.annotation, "__name__", None) or repr(self.annotation)
        parts = [f"annotation={annotation}"]
        if self.is_required:
            parts.append("required=True")
        else:
            parts.append("required=False")
            if self.default is not NODEFAULT:
                parts.append(f"default={self.default!r}")
            elif self.default_factory is not NODEFAULT:
                factory = getattr(self.default_factory, "__name__", None) or repr(
                    self.default_factory
                )
                parts.append(f"default_factory={factory}")
        return f"FieldInfo({', '.join(parts)})"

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

        if isinstance(default, cls):
            metadata.append(default)
        elif default is not NODEFAULT:
            if any(
                isinstance(item, cls)
                and ("default" in item._attributes_set or "default_factory" in item._attributes_set)
                for item in metadata
            ):
                raise TypeError(
                    "Field default is specified both in Annotated metadata and as a class attribute"
                )
            metadata.append(cls(default=default))

        return cls._construct(metadata, annotation=annotation)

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
        result.metadata = tuple(merged_metadata)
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
        result.metadata = self.metadata
        result._attributes_set = self._attributes_set
        return cast(Self, result)
