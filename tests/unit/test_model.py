from typing import Any

import pytest

from rune import BaseModel, ValidationError


class UltraSimpleModel(BaseModel):
    a: float
    b: int = 10


class ParentModel(BaseModel):
    grape: bool
    banana: UltraSimpleModel


class TestModel:
    def test_success(self) -> None:
        class Model(BaseModel):
            a: float
            b: int = 10

        m = Model(a=10.2)
        assert m.a == 10.2
        assert m.b == 10

    def test_field_order(self) -> None:
        class Model(BaseModel):
            c: float
            b: int = 10
            a: str
            d: dict = {}  # noqa

        assert list(Model.model_fields.keys()) == ["c", "b", "a", "d"]

    def test_any(self) -> None:
        class AnyModel(BaseModel):
            a: Any = 10
            b: object = 20

        m = AnyModel()
        assert m.a == 10
        assert m.b == 20

        m = AnyModel(a="foobar", b="barfoo")
        assert m.a == "foobar"
        assert m.b == "barfoo"

    def test_parent_sub_model(self) -> None:
        m = ParentModel(grape=1, banana={"a": 1})
        assert m.grape is True
        assert m.banana.a == 1.0
        assert m.banana.b == 10
        assert repr(m) == "ParentModel(grape=True, banana=UltraSimpleModel(a=1.0, b=10))"

    def test_parent_sub_model_fails(self) -> None:
        with pytest.raises(ValidationError):
            ParentModel(grape=1, banana=123)

    def test_set_attr(self) -> None:
        m = UltraSimpleModel(a=10.2)
        assert m.model_dump() == {"a": 10.2, "b": 10}

        m.b = 20
        assert m.model_dump() == {"a": 10.2, "b": 20}

    def test_model_property_attribute_error(self) -> None:
        class Model(BaseModel):
            @property
            def a_property(self):
                raise AttributeError("Internal Error")

        with pytest.raises(AttributeError, match="Internal Error"):
            Model().a_property()
