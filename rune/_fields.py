import sys
from typing import Any, ClassVar, NamedTuple, get_origin

_MISSING = object()


class FieldDefinition(NamedTuple):
    name: str
    annotation: Any
    default: Any
    has_default: bool


def get_namespace_annotations(namespace: dict[str, Any]) -> dict[str, Any]:
    annotations = namespace.get("__annotations__")

    if annotations is not None:
        if not isinstance(annotations, dict):
            raise TypeError("__annotations__ must be a dict")
        return annotations

    if sys.version_info >= (3, 14):
        import annotationlib

        annotate = annotationlib.get_annotate_from_class_namespace(namespace)

        if annotate is not None:
            return annotationlib.call_annotate_function(
                annotate,
                annotationlib.Format.FORWARDREF,
            )

    return {}


def _module_namespace(namespace: dict[str, Any]) -> dict[str, Any] | None:
    module = sys.modules.get(namespace.get("__module__", ""))
    return None if module is None else vars(module)


def _is_class_var(annotation: Any, namespace: dict[str, Any]) -> bool:
    if annotation is ClassVar:
        return True

    module_namespace = _module_namespace(namespace)

    if isinstance(annotation, str):
        annotation = annotation.strip()

        for prefix, owner, attribute in (
            ("ClassVar", module_namespace, "ClassVar"),
            ("typing.ClassVar", module_namespace.get("typing"), "ClassVar"),
            (
                "typing_extensions.ClassVar",
                module_namespace.get("typing_extensions"),
                "ClassVar",
            ),
        ):
            if not annotation.startswith(prefix):
                continue

            suffix = annotation[len(prefix) : len(prefix) + 1]

            if suffix not in ("", "["):
                continue

            if owner is None:
                return False

            if isinstance(owner, dict):
                return owner.get(attribute) is ClassVar

            return getattr(owner, attribute) is ClassVar

        return False

    return get_origin(annotation) is ClassVar


def _is_field_descriptor(value: Any) -> bool:
    return callable(value) or hasattr(value, "__get__")


def _collect_field_definitions(
    namespace: dict[str, Any],
    *,
    include_private: bool = True,
    exclude_descriptors: bool = False,
) -> tuple[FieldDefinition, ...]:
    annotations = get_namespace_annotations(namespace)

    if not all(isinstance(name, str) for name in annotations):
        raise TypeError("__annotations__ keys must be strings")

    definitions = []

    for name, annotation in annotations.items():
        if not include_private and name.startswith("_"):
            continue

        if _is_class_var(annotation, namespace):
            continue

        has_default = name in namespace
        default = namespace[name] if has_default else _MISSING

        if exclude_descriptors and has_default and _is_field_descriptor(default):
            continue

        definitions.append(
            FieldDefinition(
                name=name,
                annotation=annotation,
                default=default,
                has_default=has_default,
            )
        )

    return tuple(definitions)


def _collect_field_annotations(
    namespace: dict[str, Any],
) -> tuple[tuple[str, Any], ...]:
    return tuple(
        (definition.name, definition.annotation)
        for definition in _collect_field_definitions(namespace)
    )
