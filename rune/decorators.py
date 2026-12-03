import functools
import inspect
from collections.abc import Callable
from types import MethodType
from typing import Any

from rune import TypeAdapter
from rune.types import AnyCallableT

__all__ = [
    "validate_call",
]


def validate_call(
    func: AnyCallableT | None = None,
) -> AnyCallableT | Callable[[AnyCallableT], AnyCallableT]:
    def validate(func: AnyCallableT) -> AnyCallableT:
        _check_function_type(func)
        wrapper = _ValidateCallWrapper(func)
        return functools.update_wrapper(wrapper, func)

    if func is not None:
        return validate(func)

    return validate


def _check_function_type(func: object) -> None:
    if isinstance(func, (staticmethod, classmethod, property)):
        name = type(func).__name__
        raise TypeError(f"The `@{name}` decorator should be applied after `@validate_call`")
    if inspect.isclass(func):
        raise TypeError("validate_call should be applied to functions, not classes")
    if not callable(func):
        raise TypeError(
            "validate_call should be applied to functions, methods, partials, or lambdas"
        )


class _ValidateCallWrapper:
    def __init__(self, func: AnyCallableT) -> None:
        self.func = func
        self.signature = inspect.signature(func)
        self.adapters = {
            name: TypeAdapter(parameter.annotation)
            for name, parameter in self.signature.parameters.items()
            if parameter.annotation is not inspect.Parameter.empty
        }
        self.returned_adapter = (
            TypeAdapter(self.signature.return_annotation)
            if self.signature.return_annotation is not inspect.Signature.empty
            else None
        )

    def __get__(self, instance: Any, owner: type | None = None) -> Any:
        if instance is None:
            return self
        return MethodType(self.__call__, instance)

    def __call__(self, /, *args: Any, **kwargs: Any) -> Any:
        bound = self.signature.bind(*args, **kwargs)
        bound.apply_defaults()

        for name, value in list(bound.arguments.items()):
            adapter = self.adapters.get(name)
            if adapter is None:
                continue
            parameter = self.signature.parameters[name]
            if parameter.kind is inspect.Parameter.VAR_POSITIONAL:
                bound.arguments[name] = tuple(adapter.validate_python(item) for item in value)
            elif parameter.kind is inspect.Parameter.VAR_KEYWORD:
                bound.arguments[name] = {
                    key: adapter.validate_python(item) for key, item in value.items()
                }
            else:
                bound.arguments[name] = adapter.validate_python(value)

        result = self.func(*bound.args, **bound.kwargs)

        if self.returned_adapter is not None:
            result = self.returned_adapter.validate_python(result)

        return result
