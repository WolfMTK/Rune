use pyo3::{
    Bound, PyAny, PyResult, Python,
    exceptions::PyTypeError,
    ffi,
    prelude::PyAnyMethods,
    types::{PyDict, PyDictMethods, PyList, PyListMethods, PyTuple},
};

use crate::common::{
    failure::LengthRule,
    reader::{Key, Reader, kind},
    structures::{
        converter::decode::Converter,
        enums::{ArrayOutput, PathSegment, Shape},
        plan::{ArrayPlan, TuplePlan},
    },
    types::{Decoded, Length, NodeId, Outcome},
};

#[inline]
pub(super) fn json_dict(py: Python<'_>, capacity: usize) -> PyResult<Bound<'_, PyDict>> {
    #[cfg(all(target_os = "linux", not(any(GraalPy, PyPy, Py_3_14))))]
    if capacity > 5 {
        unsafe extern "C" {
            fn _PyDict_NewPresized(size: ffi::Py_ssize_t) -> *mut ffi::PyObject;
        }
        unsafe {
            return Ok(Bound::from_owned_ptr_or_err(
                py,
                _PyDict_NewPresized(capacity.min(64) as isize),
            )?
            .cast_into_unchecked::<PyDict>());
        }
    }
    let _ = capacity;
    Ok(PyDict::new(py))
}

pub(super) struct ListBuilder<'py> {
    list: Bound<'py, PyList>,
}

#[allow(clippy::undocumented_unsafe_blocks)]
impl<'py> ListBuilder<'py> {
    pub(super) fn new(py: Python<'py>, len: usize) -> PyResult<Self> {
        let list = unsafe {
            let list = Bound::from_owned_ptr_or_err(py, ffi::PyList_New(len.min(16) as isize))?
                .cast_into_unchecked::<PyList>();
            (*list.as_ptr().cast::<ffi::PyListObject>()).ob_base.ob_size = 0;
            list
        };
        Ok(Self { list })
    }

    #[inline(always)]
    pub(super) fn push(&self, item: Bound<'py, PyAny>) -> PyResult<()> {
        let pointer = self.list.as_ptr();
        unsafe {
            let list = pointer.cast::<ffi::PyListObject>();
            let len = (*list).ob_base.ob_size;
            if (*list).allocated > len {
                ffi::PyList_SET_ITEM(pointer, len, item.into_ptr());
                (*list).ob_base.ob_size = len + 1;
                return Ok(());
            }
        }
        self.list.append(item)
    }

    pub(super) fn finish(self) -> Bound<'py, PyAny> {
        self.list.into_any()
    }
}

impl<'p, 'py, 'a, W: Reader<'a>> Converter<'p, 'py, W> {
    pub(crate) fn decode_array(
        &mut self,
        array: &ArrayPlan,
        calls_user_code: bool,
    ) -> Decoded<'py> {
        let py = self.py;
        if matches!(array.output, ArrayOutput::List) {
            return self.decode_list(array, calls_user_code);
        }
        self.expect_kind(kind::ARRAY, "array", kind::container_name)?;
        let length = if array.is_variadic {
            Length::at_least(0)
        } else {
            Length::exactly(array.items.len())
        };
        let item_hint = array
            .is_variadic
            .then(|| self.plan.decode_hint(array.items[0]));
        let start = self.items.len();
        if !array.is_variadic {
            self.items.reserve(array.items.len());
        }
        let items_in_key = match array.output {
            ArrayOutput::List => false,
            ArrayOutput::Tuple => self.in_key,
            ArrayOutput::Converted => W::BINARY && array.hashable_items,
        };
        let outer = std::mem::replace(&mut self.in_key, items_in_key);
        let decoded = self.decode_sequence(&length, calls_user_code, |this, index| {
            let item_node = array.items[if array.is_variadic { 0 } else { index }];
            let item = match item_hint {
                Some(hint) => this.decode_node_hint(item_node, hint)?,
                None => this.decode_node(item_node)?,
            };
            this.items.push(item);
            Ok(())
        });
        self.in_key = outer;
        if let Err(fail) = decoded {
            self.items.truncate(start);
            return Err(fail);
        }
        let items = self.items.drain(start..);
        Ok(match array.output {
            ArrayOutput::List => unreachable!(),
            ArrayOutput::Tuple => PyTuple::new(py, items)?.into_any(),
            ArrayOutput::Converted => array.container.bind(py).call1((PyList::new(py, items)?,))?,
        })
    }

    fn decode_list(&mut self, array: &ArrayPlan, calls_user_code: bool) -> Decoded<'py> {
        self.expect_kind(kind::ARRAY, "array", kind::container_name)?;
        let length = if array.is_variadic {
            Length::at_least(0)
        } else {
            Length::exactly(array.items.len())
        };
        let outer = std::mem::replace(&mut self.in_key, false);
        let item_hint = array
            .is_variadic
            .then(|| self.plan.decode_hint(array.items[0]));
        let decoded = (|| {
            let opened = self.open_array()?;
            let list = ListBuilder::new(self.py, opened.len.unwrap_or(0))?;
            self.decode_items(
                &opened,
                &length,
                calls_user_code && length.restricts(),
                opened.start,
                0,
                |this, index| {
                    let item_node = array.items[if array.is_variadic { 0 } else { index }];
                    list.push(match item_hint {
                        Some(hint) => this.decode_node_hint(item_node, hint)?,
                        None => this.decode_node(item_node)?,
                    })?;
                    Ok(())
                },
            )?;
            Ok(list.finish())
        })();
        self.in_key = outer;
        decoded
    }

    pub(crate) fn decode_dict(
        &mut self,
        keys: Option<NodeId>,
        key: NodeId,
        values: NodeId,
    ) -> Decoded<'py> {
        self.expect_kind(kind::MAP, "object", kind::container_name)?;
        let len = self.wire.enter_map()?;
        match keys {
            None if !W::BINARY && matches!(self.plan.node(values).shape, Shape::Any) => {
                self.decode_entries(len, None, None)
            }
            None => self.decode_entries(len, Some(key), Some(values)),
            Some(keys) if W::BINARY => self.decode_binary_entries(len, keys, values),
            Some(keys) => self.decode_text_entries(len, keys, values),
        }
    }

    #[inline(never)]
    fn decode_text_entries(
        &mut self,
        len: Option<usize>,
        keys: NodeId,
        values: NodeId,
    ) -> Decoded<'py> {
        let dict = PyDict::new(self.py);
        self.each_entry(len, 0, |this, key, _| {
            let key_object = this
                .decode_key(keys, &key)
                .map_err(|fail| fail.at(PathSegment::DictKey))?;
            let value = this.decode_as_value(Some(values))?;
            Ok(dict.set_item(key_object, value)?)
        })?;
        self.wire.leave();
        Ok(dict.into_any())
    }

    #[inline(never)]
    fn decode_binary_entries(
        &mut self,
        len: Option<usize>,
        keys: NodeId,
        values: NodeId,
    ) -> Decoded<'py> {
        let dict = PyDict::new(self.py);
        self.each_item(len, 0, |this, _| {
            let key = this.decode_as_key(Some(keys))?;
            let value = this.decode_as_value(Some(values))?;
            this.insert_entry(&dict, key, value)
        })?;
        self.wire.leave();
        Ok(dict.into_any())
    }

    pub(crate) fn decode_entries(
        &mut self,
        len: Option<usize>,
        key: Option<NodeId>,
        values: Option<NodeId>,
    ) -> Decoded<'py> {
        let py = self.py;
        if !W::BINARY && values.is_none() {
            let mut index = 0;
            let layout = self.keys.object_layout(&self.wire);
            let dict = json_dict(py, self.keys.layout_len(layout))?;
            while let Some(key) = self.keys.ordered_key(py, &mut self.wire, layout, index)? {
                let value = self
                    .decode_any()
                    .map_err(|fail| fail.at(PathSegment::Ellipsis))?;
                if unsafe { ffi::PyDict_SetItem(dict.as_ptr(), key.as_ptr(), value.as_ptr()) } < 0 {
                    return Err(pyo3::PyErr::fetch(py).into());
                }
                index += 1;
            }
            self.wire.leave();
            return Ok(dict.into_any());
        }
        let dict = PyDict::new(py);
        let outer = std::mem::replace(&mut self.in_key, false);
        let filled = self.each_key(len, |this, entry| {
            let key = match entry {
                Key::Text(text) => this.keys.get(py, &text)?.into_any(),
                Key::Value(_) => this.decode_as_key(key)?,
            };
            let value = match values {
                Some(id) => this.decode_node(id),
                None => this.decode_any(),
            }
            .map_err(|fail| fail.at(PathSegment::Ellipsis))?;
            if W::BINARY {
                this.insert_entry(&dict, key, value)
            } else {
                Ok(dict.set_item(key, value)?)
            }
        });
        self.in_key = outer;
        filled?;
        self.wire.leave();
        Ok(dict.into_any())
    }

    pub(crate) fn decode_frozendict(
        &mut self,
        class: &Bound<'py, PyAny>,
        keys: Option<NodeId>,
        key: NodeId,
        values: NodeId,
    ) -> Decoded<'py> {
        let dict = self.decode_dict(keys, key, values)?;
        Ok(class.call1((dict,))?)
    }

    pub(crate) fn decode_named_tuple(
        &mut self,
        tuple: &TuplePlan,
        calls_user_code: bool,
    ) -> Decoded<'py> {
        self.expect_kind(kind::ARRAY, "array", kind::container_name)?;
        let start = self.items.len();
        self.items.reserve(tuple.fields.len());
        let decoded = self.decode_sequence(&tuple.length(), calls_user_code, |this, index| {
            let value = this.decode_node(tuple.fields[index])?;
            this.items.push(value);
            Ok(())
        });
        if let Err(fail) = decoded {
            self.items.truncate(start);
            return Err(fail);
        }
        let args = PyTuple::new(self.py, self.items.drain(start..))?;
        let class = tuple.class.bind(self.py);
        Ok(class.call1(args)?)
    }

    fn insert_entry(
        &self,
        dict: &Bound<'py, PyDict>,
        key: Bound<'py, PyAny>,
        value: Bound<'py, PyAny>,
    ) -> Outcome<()> {
        match dict.set_item(key, value) {
            Err(err) if err.is_instance_of::<PyTypeError>(self.py) => Err(self
                .wire
                .error("MessagePack data is malformed: map keys must be hashable")
                .into()),
            inserted => Ok(inserted?),
        }
    }
}
