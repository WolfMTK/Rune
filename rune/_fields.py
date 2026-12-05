import sys
from typing import Any, ClassVar, get_origin


def _namespace_annotations(namespace: dict[str, Any]) -> dict[str, Any]:
    annotations = namespace.get("__annotations__")
    if annotations is not None:
        if not isinstance(annotations, dict):
            raise TypeError("__annotations__ must be a dict")
        return annotations
    if sys.version_info >= (3, 14):
        import annotationlib

        annotate = annotationlib.get_annotate_from_class_namespace(namespace)
        if annotate is not None:
            return annotationlib.call_annotate_function(annotate, annotationlib.Format.FORWARDREF)
    return {}


def _module_namespace(namespace: dict[str, Any]) -> dict[str, Any] | None:
    module = sys.modules.get(namespace.get("__module__", ""))
    return None if module is None else vars(module)


def _is_class_var(annotation: Any, namespace: dict[str, Any]) -> bool:
    if annotation is ClassVar:
        return True
    if type(annotation) is str:
        for prefix in ("ClassVar", "typing.ClassVar"):
            if annotation.startswith(prefix) and annotation[len(prefix) : len(prefix) + 1] in (
                "",
                "[",
            ):
                module_namespace = _module_namespace(namespace)
                if module_namespace is None:
                    return False
                if prefix == "ClassVar":
                    return module_namespace.get("ClassVar") is ClassVar
                typing_module = module_namespace.get("typing")
                if typing_module is None:
                    return False
                return typing_module.ClassVar is ClassVar
        return False
    return get_origin(annotation) is ClassVar


def _collect_field_annotations(
    namespace: dict[str, Any],
) -> tuple[tuple[str, Any], ...]:
    annotations = _namespace_annotations(namespace)

    if not all(isinstance(name, str) for name in annotations):
        raise TypeError("__annotations__ keys must be strings")

    return tuple(
        (name, annotation)
        for name, annotation in annotations.items()
        if not _is_class_var(annotation, namespace)
    )
