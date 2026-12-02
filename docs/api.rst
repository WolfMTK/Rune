API Docs
========

Structs
-------

.. currentmodule:: rune

.. autoclass:: Struct

.. autoclass:: StructMeta(name, bases, namespace, /, **struct_config)

.. autofunction:: field

.. autofunction:: defstruct

.. autofunction:: rune.structs.replace

.. autofunction:: rune.structs.asdict

.. autofunction:: rune.structs.astuple

.. autofunction:: rune.structs.force_setattr

.. autofunction:: rune.structs.fields

.. autoclass:: rune.structs.FieldInfo

.. autoclass:: rune.structs.StructConfig

.. autodata:: NODEFAULT
   :no-value:

Meta
----

.. autoclass:: Meta
    :members:


Raw
---

.. currentmodule:: rune

.. autoclass:: Raw
    :members:

Unset
-----

.. autodata:: UNSET
   :no-value:

.. autoclass:: UnsetType


JSON
----

.. currentmodule:: rune.json

.. autoclass:: Encoder
    :members: encode, encode_lines, encode_into

.. autoclass:: Decoder
    :members: decode, decode_lines

.. autofunction:: encode

.. autofunction:: decode

.. autofunction:: format


MessagePack
-----------

.. currentmodule:: rune.msgpack

.. autoclass:: Encoder
    :members: encode, encode_into

.. autoclass:: Decoder
    :members: decode

.. autoclass:: Ext
    :members:

.. autofunction:: encode

.. autofunction:: decode


YAML
----

.. currentmodule:: rune.yaml

.. autofunction:: encode

.. autofunction:: decode


TOML
----

.. currentmodule:: rune.toml

.. autofunction:: encode

.. autofunction:: decode


JSON Schema
-----------

.. currentmodule:: rune.json

.. autofunction:: schema

.. autofunction:: schema_components


.. _inspect-api:


Converters
----------

.. currentmodule:: rune

.. autofunction:: convert

.. autofunction:: to_builtins


Inspect
-------

.. currentmodule:: rune.inspect

.. autofunction:: is_struct
.. autofunction:: is_struct_type
.. autofunction:: type_info
.. autofunction:: multi_type_info
.. autoclass:: Metadata
.. autoclass:: AnyType
.. autoclass:: NoneType
.. autoclass:: BoolType
.. autoclass:: IntType
.. autoclass:: FloatType
.. autoclass:: StrType
.. autoclass:: BytesType
.. autoclass:: ByteArrayType
.. autoclass:: MemoryViewType
.. autoclass:: DateTimeType
.. autoclass:: TimeType
.. autoclass:: DateType
.. autoclass:: TimeDeltaType
.. autoclass:: UUIDType
.. autoclass:: DecimalType
.. autoclass:: ExtType
.. autoclass:: RawType
.. autoclass:: EnumType
.. autoclass:: LiteralType
.. autoclass:: CustomType
.. autoclass:: UnionType
    :members:
.. autoclass:: ListType
.. autoclass:: SetType
.. autoclass:: FrozenSetType
.. autoclass:: DictType
.. autoclass:: TypedDictType
.. autoclass:: FrozenDictType
.. autoclass:: VarTupleType
.. autoclass:: TupleType
.. autoclass:: Field
.. autoclass:: NamedTupleType
.. autoclass:: DataclassType
.. autoclass:: StructType


Exceptions
----------

.. currentmodule:: rune

.. autoexception:: EncodeError
    :show-inheritance:

.. autoexception:: DecodeError
    :show-inheritance:

.. autoexception:: ValidationError
    :show-inheritance:
