import re
import warnings
from collections.abc import Callable
from functools import cached_property
from types import FunctionType, ModuleType
from typing import Annotated, Any, ClassVar, Literal
from uuid import UUID, uuid4

import pytest
from pydantic import PrivateAttr, SecretStr, computed_field

# TODO: Update the import after moving Field
from rune.fields import Field
from rune.validators import AfterValidator

from rune import BaseModel, ConfigDict, ValidationError


class UltraSimpleModel(BaseModel):
    a: float
    b: int = 10


class ParentModel(BaseModel):
    grape: bool
    banana: UltraSimpleModel


class NoneCheckModel(BaseModel):
    existing_str_value: str = "foo"
    required_str_value: str = ...
    required_str_none_value: str | None = ...
    existing_bytes_value: bytes = b"foo"
    required_bytes_value: bytes = ...
    required_bytes_none_value: bytes | None = ...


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

    def test_ultra_simple_repr(self) -> None:
        m = UltraSimpleModel(a=10.2)
        assert str(m) == "a=10.2 b=10"
        assert repr(m) == "UltraSimpleModel(a=10.2, b=10)"
        assert (
            repr(UltraSimpleModel.model_fields["a"]) == "FieldInfo(annotation=float, required=True)"
        )
        assert (
            repr(UltraSimpleModel.model_fields["b"])
            == "FieldInfo(annotation=int, required=False, default=10)"
        )
        assert dict(m) == {"a": 10.2, "b": 10}
        assert m.model_dump() == {"a": 10.2, "b": 10}
        assert m.model_dump_json() == '{"a":10.2,"b":10}'
        assert str(m) == "a=10.2 b=10"

    def test_default_factory_field(self) -> None:
        def myfunc():
            return 1

        class Model(BaseModel):
            a: int = Field(default_factory=myfunc)

        m = Model()
        assert str(m) == "a=1"
        assert (
            repr(Model.model_fields["a"])
            == "FieldInfo(annotation=int, required=False, default_factory=myfunc)"
        )
        assert dict(m) == {"a": 1}
        assert m.model_dump_json() == '{"a":1}'

    def test_required(self) -> None:
        # same as below but defined here so class definition occurs inside the test
        class Model(BaseModel):
            a: float
            b: int = 10

        m = Model(a=10.2)
        assert m.model_dump() == dict(a=10.2, b=10)

        with pytest.raises(ValidationError) as exc_info:
            Model()
        assert exc_info.value.errors(include_url=False) == [
            {"type": "missing", "loc": ("a",), "msg": "Field required", "input": {}}
        ]

    def test_class_var(self) -> None:
        class MyModel(BaseModel):
            a: ClassVar
            b: ClassVar[int] = 1
            c: int = 2

        assert list(MyModel.model_fields.keys()) == ["c"]

        class MyOtherModel(MyModel):
            a = ""
            b = 2

        assert list(MyOtherModel.model_fields.keys()) == ["c"]

    def test_untyped_fields_warning(self) -> None:
        with pytest.raises(
            TypeError,
            match=re.escape(
                "A non-annotated attribute was detected: `x = 1`. "
                "All model fields require a type annotation; "
                "if `x` is not meant to be a field, you may be able to resolve this error "
                "by annotating it as a `ClassVar` or updating `model_config['ignored_types']`."
            ),
        ):

            class WarningModel(BaseModel):
                x = 1

        # Prove that annotating with ClassVar prevents the warning
        class NonWarningModel(BaseModel):
            x: ClassVar = 1

    def test_untyped_fields_error(self) -> None:
        with pytest.raises(TypeError, match="Field 'a' requires a type annotation"):

            class Model(BaseModel):
                a = Field("foobar")

    def test_two_defaults(self) -> None:
        with pytest.raises(TypeError, match=r"^cannot specify both default and default_factory$"):

            class Model(BaseModel):
                a: int = Field(default=3, default_factory=lambda: 3)

    def test_default_factory(self) -> None:
        class ValueModel(BaseModel):
            uid: UUID = uuid4()

        m1 = ValueModel()
        m2 = ValueModel()
        assert m1.uid == m2.uid

        class DynamicValueModel(BaseModel):
            uid: UUID = Field(default_factory=uuid4)

        m1 = DynamicValueModel()
        m2 = DynamicValueModel()
        assert isinstance(m1.uid, UUID)
        assert m1.uid != m2.uid

        # With a callable: we still should be able to set callables as defaults
        class FunctionModel(BaseModel):
            a: int = 1
            uid: Callable[[], UUID] = Field(uuid4)

        m = FunctionModel()
        assert m.uid is uuid4

        # Returning a singleton from a default_factory is supported
        class MySingleton:
            pass

        MY_SINGLETON = MySingleton()

        class SingletonFieldModel(BaseModel):
            model_config = ConfigDict(arbitrary_types_allowed=True)
            singleton: MySingleton = Field(default_factory=lambda: MY_SINGLETON)

        assert SingletonFieldModel().singleton is SingletonFieldModel().singleton

    def test_default_factory_called_once(self) -> None:
        """It should call only once the given factory by default"""

        class Seq:
            def __init__(self):
                self.v = 0

            def __call__(self):
                self.v += 1
                return self.v

        class MyModel(BaseModel):
            id: int = Field(default_factory=Seq())

        m1 = MyModel()
        assert m1.id == 1
        m2 = MyModel()
        assert m2.id == 2
        assert m1.id == 1

    def test_default_factory_called_once_2(self) -> None:
        """It should call only once the given factory by default"""

        v = 0

        def factory():
            nonlocal v
            v += 1
            return v

        class MyModel(BaseModel):
            id: int = Field(default_factory=factory)

        m1 = MyModel()
        assert m1.id == 1
        m2 = MyModel()
        assert m2.id == 2

    def test_default_copy(self) -> None:
        class User(BaseModel):
            friends: list[int] = Field(default_factory=lambda: [])

        u1 = User()
        u2 = User()
        assert u1.friends is not u2.friends

    def test_population_by_field_name(self) -> None:
        class Model(BaseModel):
            model_config = ConfigDict(validate_by_name=True)
            a: str = Field(alias="_a")

        assert Model(a="different").a == "different"
        assert Model(a="different").model_dump() == {"a": "different"}
        assert Model(a="different").model_dump(by_alias=True) == {"_a": "different"}

    def test_field_exclude(self) -> None:
        class User(BaseModel):
            _priv: int = PrivateAttr()
            id: int
            username: str
            password: SecretStr = Field(exclude=True)
            hobbies: list[str]

        my_user = User(
            id=42, username="JohnDoe", password="hashedpassword", hobbies=["scuba diving"]
        )

        my_user._priv = 13
        assert my_user.id == 42
        assert my_user.password.get_secret_value() == "hashedpassword"
        assert my_user.model_dump() == {
            "id": 42,
            "username": "JohnDoe",
            "hobbies": ["scuba diving"],
        }

    def test_field_exclude_if(self) -> None:
        class Model(BaseModel):
            a: int = Field(exclude_if=lambda x: x > 1)
            b: str = Field(exclude_if=lambda x: "foo" in x)

        assert Model(a=0, b="bar").model_dump() == {"a": 0, "b": "bar"}
        assert Model(a=2, b="bar").model_dump() == {"b": "bar"}
        assert Model(a=0, b="foo").model_dump() == {"a": 0}
        assert Model(a=0, b="foo").model_dump(exclude={"a"}) == {}
        assert Model(a=2, b="foo").model_dump() == {}

        assert Model(a=0, b="bar").model_dump_json() == '{"a":0,"b":"bar"}'
        assert Model(a=2, b="bar").model_dump_json() == '{"b":"bar"}'
        assert Model(a=0, b="foo").model_dump_json() == '{"a":0}'
        assert Model(a=0, b="foo").model_dump_json(exclude={"a"}) == "{}"
        assert Model(a=2, b="foo").model_dump_json() == "{}"

    def test_dict_exclude_unset_populated_by_alias(self) -> None:
        class MyModel(BaseModel):
            model_config = ConfigDict(validate_by_name=True)
            a: str = Field("default", alias="alias_a")
            b: str = Field("default", alias="alias_b")

        m = MyModel(alias_a="a")

        assert m.model_dump(exclude_unset=True) == {"a": "a"}
        assert m.model_dump(exclude_unset=True, by_alias=True) == {"alias_a": "a"}

    def test_dict_exclude_unset_populated_by_alias_with_extra(self) -> None:
        class MyModel(BaseModel):
            model_config = ConfigDict(extra="allow")
            a: str = Field("default", alias="alias_a")
            b: str = Field("default", alias="alias_b")

        m = MyModel(alias_a="a", c="c")

        assert m.model_dump(exclude_unset=True) == {"a": "a", "c": "c"}
        assert m.model_dump(exclude_unset=True, by_alias=True) == {"alias_a": "a", "c": "c"}

    def test_model_fields_class_only(self) -> None:
        class Model(BaseModel):
            x: int
            y: int = 2

            @computed_field
            @property
            def area(self) -> int:
                return self.x * self.y

        assert list(Model.model_fields) == ["x", "y"]
        assert list(Model.model_computed_fields) == ["area"]

        m = Model(x=1)
        with pytest.raises(AttributeError, match="'Model' object has no attribute 'model_fields'"):
            _ = m.model_fields  # pyright: ignore[reportAttributeAccessIssue]
        with pytest.raises(
            AttributeError, match="'Model' object has no attribute 'model_computed_fields'"
        ):
            _ = m.model_computed_fields  # pyright: ignore[reportAttributeAccessIssue]

    def test_fields_set(self) -> None:
        class MyModel(BaseModel):
            a: int
            b: int = 2

        m = MyModel(a=5)
        assert m.model_fields_set == {"a"}

        m.b = 2
        assert m.model_fields_set == {"a", "b"}

        m = MyModel(a=5, b=2)
        assert m.model_fields_set == {"a", "b"}

    def test_dir_fields(self) -> None:
        class MyModel(BaseModel):
            attribute_a: int
            attribute_b: int = 2

        m = MyModel(attribute_a=5)

        assert "model_dump" in dir(m)
        assert "model_dump_json" in dir(m)
        assert "attribute_a" in dir(m)
        assert "attribute_b" in dir(m)

    def test_value_field_name_shadows_attribute(self) -> None:
        with pytest.raises(
            TypeError,
            match="A non-annotated attribute was detected: `model_json_schema = 'abc'`",
        ):

            class BadModel(BaseModel):
                # Conflicts with the BaseModel's model_json_schema() class method,
                # but has no annotation
                model_json_schema = "abc"

    def test_custom_init_subclass_params(self) -> None:
        class DerivedModel(BaseModel):
            def __init_subclass__(cls, something):
                cls.something = something

        class NewModel(DerivedModel, something=2):
            something: ClassVar = 1

        assert NewModel.something == 2

    def test_reuse_same_field(self) -> None:
        required_field = Field()

        class Model1(BaseModel):
            required: str = required_field

        class Model2(BaseModel):
            required: str = required_field

        with pytest.raises(ValidationError):
            Model1.model_validate({})
        with pytest.raises(ValidationError):
            Model2.model_validate({})

    def test_shadow_attribute_warn_for_redefined_fields(self) -> None:
        class Parent:
            foo: bool = False

        with warnings.catch_warnings(record=True) as captured_warnings:
            warnings.simplefilter("always")

            class ChildWithoutRedefinedField(BaseModel, Parent):
                pass

            assert len(captured_warnings) == 0

        with pytest.warns(
            UserWarning,
            match=r'"foo" in ".*ChildWithRedefinedField" shadows an attribute in parent ".*Parent"',
        ):

            class ChildWithRedefinedField(BaseModel, Parent):
                foo: bool = True

    def test_cannot_use_leading_underscore_field_names(self) -> None:
        with pytest.raises(
            TypeError,
            match="Fields must not use names with leading underscores; e.g., use 'x' instead of '_x'",  # noqa
        ):

            class Model1(BaseModel):
                _x: int = Field(alias="x")

        with pytest.raises(
            TypeError,
            match="Fields must not use names with leading underscores; e.g., use 'x__' instead of '__x__'",  # noqa
        ):

            class Model2(BaseModel):
                __x__: int = Field()

        with pytest.raises(
            TypeError,
            match="Fields must not use names with leading underscores; e.g., use 'my_field' instead of '___'",  # noqa
        ):

            class Model3(BaseModel):
                ___: int = Field(default=1)

    def test_shadow_attribute(self) -> None:
        class Model(BaseModel):
            foo: str

            @classmethod
            def __rune_init_subclass__(cls, **kwargs: Any):
                super().__rune_init_subclass__(**kwargs)
                for key in cls.model_fields.keys():
                    setattr(cls, key, getattr(cls, key, "") + " edited!")

        class One(Model):
            foo: str = "abc"

        with pytest.warns(
            UserWarning, match=r'"foo" in ".*Two" shadows an attribute in parent ".*One"'
        ):

            class Two(One):
                foo: str

        with pytest.warns(
            UserWarning, match=r'"foo" in ".*Three" shadows an attribute in parent ".*One"'
        ):

            class Three(One):
                foo: str = "xyz"

        assert getattr(Model, "foo", None) is None
        assert getattr(One, "foo", None) == " edited!"
        assert getattr(Two, "foo", None) == " edited! edited!"
        assert getattr(Three, "foo", None) == " edited! edited!"


class TestModelAnnotatedFields:
    def test_field_reuse(self) -> None:
        field = Field(description="Long description")

        class Model(BaseModel):
            one: int = field

        assert Model(one=1).model_dump() == {"one": 1}

        class AnnotatedModel(BaseModel):
            one: Annotated[int, field]

        assert AnnotatedModel(one=1).model_dump() == {"one": 1}

    def test_merge_field_infos_ordering(self) -> None:
        TheType = Annotated[
            int,
            AfterValidator(lambda x: x),
            Field(le=2),
            AfterValidator(lambda x: x * 2),
            Field(lt=4),
        ]

        class Model(BaseModel):
            x: TheType

        assert Model(x=1).x == 2

        with pytest.raises(ValidationError) as exc_info:
            Model(x=2)
        # insert_assert(exc_info.value.errors(include_url=False))
        assert exc_info.value.errors(include_url=False) == [
            {
                "type": "less_than",
                "loc": ("x",),
                "msg": "Input should be less than 4",
                "input": 2,
                "ctx": {"lt": 4},
            }
        ]

        with pytest.raises(ValidationError) as exc_info:
            Model(x=3)
        # insert_assert(exc_info.value.errors(include_url=False))
        assert exc_info.value.errors(include_url=False) == [
            {
                "type": "less_than_equal",
                "loc": ("x",),
                "msg": "Input should be less than or equal to 2",
                "input": 3,
                "ctx": {"le": 2},
            }
        ]

    def test_annotated_private_field_with_default(self) -> None:
        class AnnotatedPrivateFieldModel(BaseModel):
            _foo: Annotated[int, PrivateAttr(default=1)]
            _bar: Annotated[str, "hello"]
            _baz: "Annotated[str, PrivateAttr(default=2)]"

        model = AnnotatedPrivateFieldModel()
        assert model._foo == 1
        assert model._baz == 2

        assert model.__rune_private__ == {"_foo": 1, "_baz": 2}

        with pytest.raises(AttributeError):
            assert model._bar

        model._bar = "world"
        assert model._bar == "world"
        assert model.__rune_private__ == {"_foo": 1, "_bar": "world", "_baz": 2}

        with pytest.raises(AttributeError):
            assert model.bar


class TestModelInheritance:
    def test_inherited_class_vars(
        self, create_module: Callable[[FunctionType | str, bool, str | None], ModuleType]
    ) -> None:
        @create_module
        def module():

            from rune import BaseModel

            class Base(BaseModel):
                CONST1: "typing.ClassVar[str]" = "a"  # noqa
                CONST2: "ClassVar[str]" = "b"

        class Child(module.Base):
            pass

        assert Child.CONST1 == "a"
        assert Child.CONST2 == "b"

    def test_inherited_model_field_copy(self) -> None:
        class Image(BaseModel):
            path: str

            def __hash__(self):
                return id(self)

        class Item(BaseModel):
            images: set[Image]

        image_1 = Image(path="my_image1.png")
        image_2 = Image(path="my_image2.png")

        item = Item(images={image_1, image_2})
        assert image_1 in item.images

        assert id(image_1) in {id(image) for image in item.images}
        assert id(image_2) in {id(image) for image in item.images}
