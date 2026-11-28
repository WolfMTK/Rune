use pyo3::{
    Bound, Py, PyErr, PyErrArguments, PyResult, Python, exceptions::PyRecursionError,
    sync::PyOnceLock, types::PyType,
};

static DECODE_ERROR: PyOnceLock<Py<PyType>> = PyOnceLock::new();
static VALIDATION_ERROR: PyOnceLock<Py<PyType>> = PyOnceLock::new();

fn exception_type<'py>(
    py: Python<'py>,
    cell: &PyOnceLock<Py<PyType>>,
    name: &str,
) -> PyResult<Bound<'py, PyType>> {
    cell.import(py, "rune.exceptions", name).cloned()
}

pub(crate) fn decode_error<A>(py: Python<'_>, args: A) -> PyErr
where
    A: PyErrArguments + Send + Sync + 'static,
{
    match exception_type(py, &DECODE_ERROR, "DecodeError") {
        Ok(ty) => PyErr::from_type(ty, args),
        Err(err) => err,
    }
}

pub(crate) fn validation_error<A>(py: Python<'_>, args: A) -> PyErr
where
    A: PyErrArguments + Send + Sync + 'static,
{
    match exception_type(py, &VALIDATION_ERROR, "ValidationError") {
        Ok(ty) => PyErr::from_type(ty, args),
        Err(err) => err,
    }
}

pub(crate) fn is_decode_error(py: Python<'_>, err: &PyErr) -> bool {
    exception_type(py, &DECODE_ERROR, "DecodeError")
        .is_ok_and(|ty| err.is_instance(py, ty.as_any()))
}

pub(crate) fn is_validation_error(py: Python<'_>, err: &PyErr) -> bool {
    exception_type(py, &VALIDATION_ERROR, "ValidationError")
        .is_ok_and(|ty| err.is_instance(py, ty.as_any()))
}

pub(crate) struct ParseError(Box<ParseFailure>);

struct ParseFailure {
    message: String,
    is_recursion_limit: bool,
}

impl ParseError {
    pub(crate) fn syntax(message: &str, position: usize) -> Self {
        Self(Box::new(ParseFailure {
            message: format!("{message} at byte {position}"),
            is_recursion_limit: false,
        }))
    }

    pub(crate) fn recursion_limit(position: usize) -> Self {
        Self(Box::new(ParseFailure {
            message: format!("Recursion limit exceeded at byte {position}"),
            is_recursion_limit: true,
        }))
    }
}

impl From<ParseError> for PyErr {
    fn from(err: ParseError) -> Self {
        let ParseFailure {
            message,
            is_recursion_limit,
        } = *err.0;
        if is_recursion_limit {
            return PyRecursionError::new_err(message);
        }
        Python::attach(|py| decode_error(py, message))
    }
}
