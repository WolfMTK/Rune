from typing import Annotated

import pytest
from rune.fields import Field, FieldInfo

from rune import NODEFAULT, BaseModel


class TestFieldInfo:
    def test_field_annotation_keyword_argument(self) -> None:

        with pytest.raises(TypeError) as e:
            FieldInfo.from_field(annotation=())

        assert e.value.args == ('"annotation" is not permitted as a Field keyword argument',)


class TestField:
    def test_field_info_annotated_attribute_name_clashing(self) -> None:
        with pytest.raises(TypeError):

            class SubModel(BaseModel):
                a: int = 1

            class Model(BaseModel):
                SubModel: SubModel = Field()

    def test_model_field_default_info(self) -> None:
        class Model(BaseModel):
            a: int | None = Field(default=None)
            b: int | None = None

        assert str(Model.model_fields) == (
            "{'a': FieldInfo(annotation=Union[int, NoneType], required=False, default=None), "
            "'b': FieldInfo(annotation=Union[int, NoneType], required=False, default=None)}"
        )

    def test_reused_field_not_mutated(self) -> None:
        Ann = Annotated[int, Field()]

        class Foo(BaseModel):
            f: Ann = 50

        class Bar(BaseModel):
            f: Annotated[Ann, Field()]

        assert Bar.model_fields["f"].default is NODEFAULT
