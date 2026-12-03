import functools

import pytest

from rune import validate_call


class TestValidateCall:
    def test_untyped(self) -> None:
        @validate_call
        def foo(a, b, c="x", *, d="y"):
            return ", ".join(str(arg) for arg in [a, b, c, d])

        assert foo(1, 2) == "1, 2, x, y"
        assert foo(1, {"x": 2}, c="3", d="4") == "1, {'x': 2}, 3, 4"

    @pytest.mark.parametrize("validated", (True, False))
    def test_var_args_kwargs(self, validated: bool) -> None:
        def foo(a, b, *args, d=3, **kwargs):
            return f"a={a!r}, b={b!r}, args={args!r}, d={d!r}, kwargs={kwargs!r}"

        if validated:
            foo = validate_call(foo)

        assert foo(1, 2) == "a=1, b=2, args=(), d=3, kwargs={}"
        assert foo(1, 2, 3, d=4) == "a=1, b=2, args=(3,), d=4, kwargs={}"
        assert foo(*[1, 2, 3], d=4) == "a=1, b=2, args=(3,), d=4, kwargs={}"
        assert foo(1, 2, args=(10, 11)) == "a=1, b=2, args=(), d=3, kwargs={'args': (10, 11)}"
        assert foo(1, 2, 3, args=(10, 11)) == "a=1, b=2, args=(3,), d=3, kwargs={'args': (10, 11)}"
        assert foo(1, 2, 3, e=10) == "a=1, b=2, args=(3,), d=3, kwargs={'e': 10}"
        assert foo(1, 2, kwargs=4) == "a=1, b=2, args=(), d=3, kwargs={'kwargs': 4}"
        assert foo(1, 2, kwargs=4, e=5) == "a=1, b=2, args=(), d=3, kwargs={'kwargs': 4, 'e': 5}"

    def test_partial(self) -> None:
        def my_wrapped_function(a: int, b: int, c: int):
            return a + b + c

        my_partial_function = functools.partial(my_wrapped_function, c=3)
        f = validate_call(my_partial_function)
        assert f(1, 2) == 6

    def test_positional_and_keyword_with_same_name(self) -> None:
        @validate_call
        def f(a: int, /, **kwargs):
            return a, kwargs

        assert f(1, a=2) == (1, {"a": 2})

    def test_dynamic_method_decoration(self):
        class Foo:
            def bar(self, value: str) -> str:
                return f"bar-{value}"

        Foo.bar = validate_call(Foo.bar)
        assert Foo.bar

        foo = Foo()
        assert foo.bar("test") == "bar-test"

    def test_validate_call_self_parameter(self) -> None:
        @validate_call
        def func(self: int):
            return self

        assert func(self=1) == 1

    def test_do_not_call_repr_on_validate_call(self) -> None:
        class Class:
            @validate_call
            def __init__(self, number: int) -> None: ...

            def __repr__(self) -> str:
                raise AssertionError()

        Class(50)

    def test_validate_bare_none(self) -> None:
        @validate_call
        def func(f: None):
            return f

        assert func(f=None) is None
