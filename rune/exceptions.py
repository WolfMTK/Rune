class EncodeError(Exception):
    """An error occurred while encoding an object."""


class DecodeError(Exception):
    """An error occurred while decoding an object."""


class ValidationError(DecodeError):
    """The message didn't match the expected schema."""
