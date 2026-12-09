use pyo3::{
    Bound, IntoPyObjectExt, PyAny, PyErr, PyResult, Python,
    exceptions::{PyOverflowError, PyTypeError, PyValueError},
    prelude::PyAnyMethods,
    types::PyTuple,
};

use crate::{
    common::{
        failure::with_path,
        reader::kind,
        structures::enums::{Failure, PathSegment},
    },
    exceptions::{ParseError, is_decode_error, is_validation_error, validation_error},
};

pub(crate) struct Fail(Box<Failure>);

fn path_item<'py>(py: Python<'py>, segment: &PathSegment) -> PyResult<Bound<'py, PyAny>> {
    match segment {
        PathSegment::MappingKey(key) => Ok(key.bind(py).clone()),
        PathSegment::Key(key) => key.into_bound_py_any(py),
        PathSegment::Index(index) => index.into_bound_py_any(py),
        PathSegment::DictKey => "[key]".into_bound_py_any(py),
        PathSegment::Ellipsis => "...".into_bound_py_any(py),
    }
}

impl Fail {
    pub(crate) fn invalid(message: String) -> Self {
        Failure::Invalid {
            message,
            reversed_path: Vec::new(),
            cause: None,
        }
        .into()
    }

    pub(crate) fn mismatch(expected: &str, got: &str) -> Self {
        Self::invalid(format!("Expected `{expected}`, got `{got}`"))
    }

    pub(crate) fn missing_field(name: &str) -> Self {
        Self::invalid(format!("Object missing required field `{name}`"))
    }

    pub(crate) fn from_hook(py: Python<'_>, err: PyErr) -> Self {
        let is_rejection =
            err.is_instance_of::<PyTypeError>(py) || err.is_instance_of::<PyValueError>(py);
        if !is_rejection || is_decode_error(py, &err) {
            return err.into();
        }
        Failure::Invalid {
            message: err.value(py).to_string(),
            reversed_path: Vec::new(),
            cause: Some(err),
        }
        .into()
    }

    pub(crate) fn at(mut self, segment: PathSegment) -> Self {
        if let Failure::Invalid { reversed_path, .. } = &mut *self.0 {
            reversed_path.push(segment);
        } else if let Failure::Python(err) = &*self.0 {
            let result = Python::attach(|py| {
                if is_validation_error(py, err) {
                    let result = path_item(py, &segment)
                        .and_then(|item| err.value(py).call_method1("_prepend_location", (item,)));
                    return result.map(|_| ());
                }
                Ok(())
            });
            if let Err(error) = result {
                return error.into();
            }
        }
        self
    }

    pub(crate) fn is_syntax(&self) -> bool {
        matches!(*self.0, Failure::Syntax(_))
    }

    pub(crate) fn is_validation(&self, py: Python<'_>) -> bool {
        match &*self.0 {
            Failure::Invalid { .. } => true,
            Failure::Python(err) => is_validation_error(py, err),
            Failure::Syntax(_) => false,
        }
    }

    pub(crate) fn into_pyerr(self, py: Python<'_>) -> PyErr {
        match *self.0 {
            Failure::Syntax(err) => err.into(),
            Failure::Python(err) => err,
            Failure::Invalid {
                message,
                reversed_path,
                cause,
            } => {
                let err = validation_error(py, with_path(message, &reversed_path));
                let location = reversed_path
                    .iter()
                    .rev()
                    .map(|item| path_item(py, item))
                    .collect::<PyResult<Vec<_>>>()
                    .and_then(|items| PyTuple::new(py, items));
                if let Err(error) = location.and_then(|loc| err.value(py).setattr("_location", loc))
                {
                    return error;
                }
                if let Some(cause) = cause {
                    err.set_cause(py, Some(cause.clone_ref(py)));
                    err.set_context(py, Some(cause));
                }
                err
            }
        }
    }
}

impl From<ParseError> for Fail {
    fn from(err: ParseError) -> Self {
        Failure::Syntax(err).into()
    }
}

impl From<PyErr> for Fail {
    fn from(err: PyErr) -> Self {
        Failure::Python(err).into()
    }
}
impl From<Failure> for Fail {
    fn from(failure: Failure) -> Self {
        Self(Box::new(failure))
    }
}

#[cold]
pub(crate) fn non_text_key(found: u16) -> Fail {
    Fail::mismatch("str", kind::container_name(found)).at(PathSegment::DictKey)
}

#[cold]
pub(crate) fn number_out_of_range() -> Fail {
    Fail::invalid("Number out of range".to_owned())
}

pub(crate) fn overflow_failure(py: Python<'_>, err: PyErr, message: &str) -> Fail {
    if err.is_instance_of::<PyOverflowError>(py) || err.is_instance_of::<PyValueError>(py) {
        Fail::invalid(message.to_owned())
    } else {
        Fail::from(err)
    }
}
