class EncodeError(Exception):
    """An error occurred while encoding an object."""


class DecodeError(Exception):
    """An error occurred while decoding an object."""


class ValidationError(DecodeError):
    """The message didn't match the expected schema."""

    def __init__(self, message: str = "", details: list[dict] | None = None) -> None:
        super().__init__(message)
        self._details = details

    def _prepend_location(self, item):
        self._details = [dict(detail, loc=(item, *detail["loc"])) for detail in self.errors()]

    def errors(self, *, include_url: bool = True) -> list[dict]:
        if self._details is not None:
            return list(self._details)
        return [
            {
                "type": "value_error",
                "loc": getattr(self, "_location", ()),
                "msg": str(self),
                "input": None,
            }
        ]
