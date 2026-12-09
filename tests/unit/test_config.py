from rune import BaseModel, ConfigDict


class TestConfigDict:
    def test_multiple_inheritance_config(self) -> None:
        class Parent(BaseModel):
            model_config = ConfigDict(frozen=True, extra="forbid")

        class Mixin(BaseModel):
            model_config = ConfigDict(use_enum_values=True)

        class Child(Mixin, Parent):
            model_config = ConfigDict(validate_by_name=True)

        assert BaseModel.model_config.get("frozen") is None
        assert BaseModel.model_config.get("validate_by_name") is None
        assert BaseModel.model_config.get("extra") is None
        assert BaseModel.model_config.get("use_enum_values") is None

        assert Parent.model_config.get("frozen") is True
        assert Parent.model_config.get("validate_by_name") is None
        assert Parent.model_config.get("extra") == "forbid"
        assert Parent.model_config.get("use_enum_values") is None

        assert Mixin.model_config.get("frozen") is None
        assert Mixin.model_config.get("validate_by_name") is None
        assert Mixin.model_config.get("extra") is None
        assert Mixin.model_config.get("use_enum_values") is True

        assert Child.model_config.get("frozen") is True
        assert Child.model_config.get("validate_by_name") is True
        assert Child.model_config.get("extra") == "forbid"
        assert Child.model_config.get("use_enum_values") is True
