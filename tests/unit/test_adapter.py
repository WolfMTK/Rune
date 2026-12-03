import json
import uuid
from typing import Annotated, Any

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
        assert adapter.validate_json('{"text":"你好，世界"}') == {"text": "你好，世界"}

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


class User(rune.Struct, omit_defaults=True):
    name: str
    age: int
    email: str | None = None


class TestDumpPython:
    @pytest.mark.parametrize(
        "instance, expected",
        [
            (1, 1),
            ("hello", "hello"),
            (True, True),
            (None, None),
            ([1, 2, 3], [1, 2, 3]),
            ({"a": 1}, {"a": 1}),
            ({1, 2}, [1, 2]),
        ],
    )
    def test_builtin_values(self, instance: Any, expected: Any) -> None:
        adapter = TypeAdapter(object)
        assert adapter.dump_python(instance) == expected

    def test_struct(self) -> None:
        adapter = TypeAdapter(User)
        user = User("alice", 30)
        assert adapter.dump_python(user) == {
            "name": "alice",
            "age": 30,
        }

    def test_struct_from_dict_validates_before_dump(self) -> None:
        adapter = TypeAdapter(User)
        result = adapter.dump_python({"name": "alice", "age": 30})
        assert result == {
            "name": "alice",
            "age": 30,
        }

    def test_struct_invalid_input_raises_validation_error(self) -> None:
        adapter = TypeAdapter(User)
        with pytest.raises(rune.ValidationError):
            adapter.dump_python({"name": "alice", "age": "30"})

    def test_nested_struct(self) -> None:
        class Team(rune.Struct):
            owner: User
            members: list[User]

        adapter = TypeAdapter(Team)
        team = Team(
            owner=User("alice", 30),
            members=[User("bob", 25)],
        )
        assert adapter.dump_python(team) == {
            "owner": {
                "name": "alice",
                "age": 30,
            },
            "members": [
                {
                    "name": "bob",
                    "age": 25,
                }
            ],
        }

    def test_bytes_are_converted_to_base64(self) -> None:
        adapter = TypeAdapter(bytes)
        assert adapter.dump_python(b"\x01\x02") == "AQI="

    def test_uuid_is_converted_to_string(self) -> None:
        adapter = TypeAdapter(uuid.UUID)
        value = uuid.uuid4()
        assert adapter.dump_python(value) == str(value)

    def test_kwargs_are_forwarded(self) -> None:
        adapter = TypeAdapter(dict[int, str])
        assert adapter.dump_python({2: "b", 1: "a"}, order="sorted") == {
            1: "a",
            2: "b",
        }


class TestDumpJson:
    def test_struct(self) -> None:
        adapter = TypeAdapter(User)
        result = adapter.dump_json(User("alice", 30))
        assert isinstance(result, bytes)
        assert result == b'{"name":"alice","age":30}'

    def test_struct_from_dict_validates_before_dump(self) -> None:
        adapter = TypeAdapter(User)
        result = adapter.dump_json({"name": "alice", "age": 30})
        assert result == b'{"name":"alice","age":30}'

    def test_struct_invalid_input_raises_validation_error(self) -> None:
        adapter = TypeAdapter(User)
        with pytest.raises(rune.ValidationError):
            adapter.dump_json({"name": "alice", "age": "30"})

    def test_nested_struct(self) -> None:
        class Team(rune.Struct):
            owner: User
            members: list[User]

        adapter = TypeAdapter(Team)
        result = adapter.dump_json(
            Team(
                owner=User("alice", 30),
                members=[User("bob", 25)],
            )
        )
        assert result == (
            b'{"owner":{"name":"alice","age":30},"members":[{"name":"bob","age":25}]}'
        )

    def test_unicode_is_not_escaped(self) -> None:
        adapter = TypeAdapter(dict[str, str])
        assert adapter.dump_json({"text": "Привет"}) == '{"text":"Привет"}'.encode()

    def test_bytes_are_base64_encoded(self) -> None:
        adapter = TypeAdapter(bytes)
        assert adapter.dump_json(b"\x01\x02") == b'"AQI="'

    def test_kwargs_are_forwarded(self) -> None:
        adapter = TypeAdapter(dict[str, str])
        assert adapter.dump_json({"b": "2", "a": "1"}, order="sorted") == (b'{"a":"1","b":"2"}')

    def test_result_can_be_parsed_as_json(self) -> None:
        adapter = TypeAdapter(User)
        result = adapter.dump_json(User("alice", 30))
        assert json.loads(result) == {
            "name": "alice",
            "age": 30,
        }


class TestJsonSchema:
    def test_primitive_schema(self) -> None:
        adapter = TypeAdapter(int)
        assert adapter.json_schema() == {"type": "integer"}

    def test_container_schema(self) -> None:
        adapter = TypeAdapter(list[int])
        assert adapter.json_schema() == {
            "type": "array",
            "items": {"type": "integer"},
        }

    def test_struct_schema(self) -> None:
        adapter = TypeAdapter(User)
        schema = adapter.json_schema(by_alias=False)

        assert schema["type"] == "object"
        assert schema["properties"]["name"]["type"] == "string"
        assert schema["properties"]["age"]["type"] == "integer"
        assert set(schema["required"]) == {"name", "age"}

    def test_struct_schema_by_alias(self) -> None:
        adapter = TypeAdapter(User)
        schema = adapter.json_schema()

        assert schema["$ref"] == "#/$defs/User"
        assert schema["$defs"]["User"]["type"] == "object"

    def test_optional_field_is_not_required(self) -> None:
        adapter = TypeAdapter(User)
        schema = adapter.json_schema(by_alias=False)

        assert "email" not in schema["required"]

    def test_constraints_are_in_schema(self) -> None:
        adapter = TypeAdapter(Annotated[int, rune.Meta(gt=0)])
        schema = adapter.json_schema()

        assert schema["type"] == "integer"
        assert schema["exclusiveMinimum"] == 0

    def test_nested_struct_schema(self) -> None:
        class Team(rune.Struct):
            owner: User
            members: list[User]

        adapter = TypeAdapter(Team)
        schema = adapter.json_schema(by_alias=False)
        team_schema = schema

        assert team_schema["type"] == "object"
        assert "owner" in team_schema["properties"]
        assert "members" in team_schema["properties"]
        assert team_schema["properties"]["owner"]["type"] == "object"
        assert team_schema["properties"]["members"]["items"]["type"] == "object"
        assert "$defs" not in schema

    def test_schema_reuse(self) -> None:
        adapter = TypeAdapter(User)

        first = adapter.json_schema()
        second = adapter.json_schema()

        assert first == second
