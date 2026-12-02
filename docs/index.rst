Rune
====

About the Project
-----------------

Rune is an experimental project that implements the full functionality of
the `rune <https://github.com/WolfMTK/Rune>`__ library and is written
in Rust.

.. warning::

   This project is not currently intended for use in production environments,
   as some algorithms need to be reviewed and the code needs to be refactored.


How to Install?
---------------

To install the project, you currently need to clone it (`Rune <https://github.com/WolfMTK/Rune>`_), as the library is
not available on PyPI.

1. Build and install the project:

   .. code-block:: bash

      uv run maturin develop --release

2. Install the dependencies:

   .. code-block:: bash

      uv sync

Usage Example (Taken from rune)
----------------------------------

**Define** your message schemas using standard Python type annotations.

.. code-block:: pycon

   >>> import rune
   >>>
   >>> class User(rune.Struct):
   ...     """A new type describing a User"""
   ...     name: str
   ...     groups: set[str] = set()
   ...     email: str | None = None

**Encode** messages as JSON or one of the many other supported protocols.

.. code-block:: pycon

   >>> alice = User("alice", groups={"admin", "engineering"})
   >>>
   >>> alice
   User(name='alice', groups={"admin", "engineering"}, email=None)
   >>>
   >>> msg = rune.json.encode(alice)
   >>>
   >>> msg
   b'{"name":"alice","groups":["admin","engineering"],"email":null}'

**Decode** messages back into Python objects with optional schema validation.

.. code-block:: pycon

   >>> rune.json.decode(msg, type=User)
   User(name='alice', groups={"admin", "engineering"}, email=None)
   >>>
   >>> rune.json.decode(b'{"name":"bob","groups":[123]}', type=User)
   Traceback (most recent call last):
     File "<stdin>", line 1, in <module>
   rune.exceptions.ValidationError: Expected `str`, got `int` - at `$.groups[0]`

.. toctree::
    :hidden:
    :maxdepth: 2
    :caption: Overview

    why.rst
    install.rst

.. toctree::
    :hidden:
    :maxdepth: 2
    :caption: User Guide

    usage.rst
    supported-types.rst
    structs.rst
    constraints.rst
    converters.rst
    jsonschema.rst
    schema-evolution.rst

.. toctree::
    :hidden:
    :maxdepth: 2
    :caption: Advanced

    extending.rst
    inspect.rst
    perf-tips.rst

.. toctree::
    :hidden:
    :maxdepth: 2
    :caption: Porting

    porting/index.rst

.. toctree::
    :hidden:
    :maxdepth: 2
    :caption: Reference

    api.rst
    examples/index.rst
    changelog.md
