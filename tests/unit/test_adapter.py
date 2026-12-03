from typing import Any

import pytest

import rune
from rune import TypeAdapter


class TestValidatePython:
    @pytest.mark.parametrize(
        "tp, value",
        [
            (int, 1),
            (str, "hello"),
            (float, 1.5),
            (bool, True),
            (list[int], [1, 2, 3]),
            (dict[str, int], {"a": 1}),
            (set[int], {1, 2}),
            (tuple[int, str], (1, "a")),
            (int | None, None),
            (int | str, 1),
            (int | str, "one"),
        ],
    )
    def test_valid(self, tp: Any, value: Any) -> None:
        adapter = TypeAdapter(tp)
        assert adapter.validate_python(value) == value

    @pytest.mark.parametrize(
        "tp, value",
        [
            (int, "1"),
            (float, "1.5"),
            (list[int], [1, "2"]),
            (dict[str, int], {"a": "1"}),
            (tuple[int, str], (1, 2)),
            (int | None, 1.5),
        ],
    )
    def test_invalid(self, tp: Any, value: Any) -> None:
        adapter = TypeAdapter(tp)
        with pytest.raises(rune.ValidationError):
            adapter.validate_python(value)

    def test_strict_rejects_string_int(self) -> None:
        adapter = TypeAdapter(int)
        with pytest.raises(rune.ValidationError):
            adapter.validate_python("123")

    def test_lax_converts_string_int(self) -> None:
        adapter = TypeAdapter(int)
        assert adapter.validate_python("123", strict=False) == 123

    def test_optional_none(self) -> None:
        adapter = TypeAdapter(int | None)
        assert adapter.validate_python(None) is None

    def test_nested_containers(self) -> None:
        adapter = TypeAdapter(list[dict[str, int]])
        assert adapter.validate_python([{"a": 1}, {"b": 2}]) == [{"a": 1}, {"b": 2}]

    def test_struct(self) -> None:
        class User(rune.Struct):
            name: str
            age: int

        adapter = TypeAdapter(User)
        user = adapter.validate_python({"name": "alice", "age": 30})

        assert isinstance(user, User)
        assert user.name == "alice"
        assert user.age == 30

    def test_struct_invalid_field_type(self) -> None:
        class User(rune.Struct):
            name: str
            age: int

        adapter = TypeAdapter(User)
        with pytest.raises(rune.ValidationError, match="Expected `int`"):
            adapter.validate_python({"name": "alice", "age": "30"})

    def test_error_contains_path(self) -> None:
        adapter = TypeAdapter(list[int])
        with pytest.raises(rune.ValidationError, match=r"\$\[1\]"):
            adapter.validate_python([1, "bad"])

    def test_strict_none_uses_default(self) -> None:
        adapter = TypeAdapter(int)
        with pytest.raises(rune.ValidationError):
            adapter.validate_python("123", strict=None)

    def test_adapter_reuse(self) -> None:
        adapter = TypeAdapter(list[int])
        assert adapter.validate_python([1, 2]) == [1, 2]
        assert adapter.validate_python([3, 4]) == [3, 4]

    def test_does_not_return_input_for_containers(self) -> None:
        adapter = TypeAdapter(list[int])
        value = [1, 2, 3]

        result = adapter.validate_python(value)

        assert result == value
        assert result is not value

    def test_invalid_input_type_error(self) -> None:
        adapter = TypeAdapter(list[int])
        with pytest.raises(rune.ValidationError, match="Expected `array`"):
            adapter.validate_python({"not": "a list"})


class TestValidateJson:
    @pytest.mark.parametrize(
        "data",
        [
            '{"name":"alice","age":30}',
            b'{"name":"alice","age":30}',
            bytearray(b'{"name":"alice","age":30}'),
        ],
    )
    def test_accepts_str_bytes_and_bytearray(self, data: str | bytes | bytearray) -> None:
        class User(rune.Struct):
            name: str
            age: int

        adapter = TypeAdapter(User)
        user = adapter.validate_json(data)

        assert isinstance(user, User)
        assert user.name == "alice"
        assert user.age == 30

    @pytest.mark.parametrize(
        "data",
        [
            "[1,2,3]",
            b"[1,2,3]",
            bytearray(b"[1,2,3]"),
        ],
    )
    def test_container(self, data: str | bytes | bytearray) -> None:
        adapter = TypeAdapter(list[int])
        assert adapter.validate_json(data) == [1, 2, 3]

    @pytest.mark.parametrize(
        "data",
        [
            "123",
            b"123",
            bytearray(b"123"),
        ],
    )
    def test_lax_mode(self, data: str | bytes | bytearray) -> None:
        adapter = TypeAdapter(int)
        assert adapter.validate_json(data, strict=False) == 123

    @pytest.mark.parametrize(
        "data",
        [
            '"123"',
            b'"123"',
            bytearray(b'"123"'),
        ],
    )
    def test_strict_mode_rejects_string_int(self, data: str | bytes | bytearray) -> None:
        adapter = TypeAdapter(int)
        with pytest.raises(rune.ValidationError):
            adapter.validate_json(data)

    def test_strict_none_uses_default(self) -> None:
        adapter = TypeAdapter(int)
        with pytest.raises(rune.ValidationError):
            adapter.validate_json('"123"', strict=None)

    def test_optional_none(self) -> None:
        adapter = TypeAdapter(int | None)
        assert adapter.validate_json("null") is None

    def test_nested_containers(self) -> None:
        adapter = TypeAdapter(list[dict[str, int]])
        assert adapter.validate_json('[{"a":1},{"b":2}]') == [
            {"a": 1},
            {"b": 2},
        ]

    def test_duplicate_keys_last_value_wins(self) -> None:
        adapter = TypeAdapter(dict[str, int])
        assert adapter.validate_json('{"x":1,"x":2}') == {"x": 2}

    def test_unicode(self) -> None:
        adapter = TypeAdapter(dict[str, str])
        assert adapter.validate_json('{"text":"hello"}') == {"text": "hello"}

    @pytest.mark.parametrize(
        "data",
        [
            "{",
            b'{"x":',
            bytearray(b"[1, 2"),
            "not json",
            b"[1, 2,]",
        ],
    )
    def test_malformed_json(self, data: str | bytes | bytearray) -> None:
        adapter = TypeAdapter(object)
        with pytest.raises(rune.DecodeError):
            adapter.validate_json(data)

    def test_invalid_json_type_raises_validation_error(self) -> None:
        class User(rune.Struct):
            name: str
            age: int

        adapter = TypeAdapter(User)
        with pytest.raises(rune.ValidationError):
            adapter.validate_json('{"name":"alice","age":"30"}')

    @pytest.mark.parametrize("data", [123, None, [], {}])
    def test_rejects_non_string_input(self, data: Any) -> None:
        adapter = TypeAdapter(int)
        with pytest.raises(TypeError):
            adapter.validate_json(data)

    def test_adapter_reuse(self) -> None:
        adapter = TypeAdapter(list[int])
        assert adapter.validate_json("[1,2]") == [1, 2]
        assert adapter.validate_json(b"[3,4]") == [3, 4]
        assert adapter.validate_json(bytearray(b"[5,6]")) == [5, 6]
