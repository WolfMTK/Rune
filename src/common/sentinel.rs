use pyo3::{pyclass, pymethods, Bound, Py, PyAny, PyResult, Python};
use pyo3::sync::PyOnceLock;

static MISSING: PyOnceLock<Py<Missing>> = PyOnceLock::new();
static NODEFAULT: PyOnceLock<Py<NoDefault>> = PyOnceLock::new();

#[pyclass(name = "_Missing", module = "rune.rune", frozen)]
pub struct Missing;

#[pymethods]
impl Missing {
    #[new]
    fn new(py: Python<'_>) -> PyResult<Py<Self>> {
        get_missing(py)
    }

    fn __repr__(&self) -> &'static str {
        "MISSING"
    }

    #[getter(__name__)]
    fn name(&self) -> &'static str {
        "MISSING"
    }

    fn __copy__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    fn __deepcopy__(slf: Py<Self>, _memo: &Bound<'_, PyAny>) -> Py<Self> {
        slf
    }

    fn __reduce__(&self) -> &'static str {
        "MISSING"
    }
}

#[pyclass(name = "_NoDefault", module = "rune.rune", frozen)]
pub struct NoDefault;

#[pymethods]
impl NoDefault {
    #[new]
    fn new(py: Python<'_>) -> PyResult<Py<Self>> {
        get_nodefault(py)
    }

    fn __repr__(&self) -> &'static str {
        "NODEFAULT"
    }

    #[getter(__name__)]
    fn name(&self) -> &'static str {
        "NODEFAULT"
    }

    fn __copy__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    fn __deepcopy__(slf: Py<Self>, _memo: &Bound<'_, PyAny>) -> Py<Self> {
        slf
    }

    fn __reduce__(&self) -> &'static str {
        "NODEFAULT"
    }
}

pub fn get_missing(py: Python<'_>) -> PyResult<Py<Missing>> {
    MISSING
        .get_or_try_init(py, || Py::new(py, Missing))
        .map(|obj| obj.clone_ref(py))
}

pub fn get_nodefault(py: Python<'_>) -> PyResult<Py<NoDefault>> {
    NODEFAULT
        .get_or_try_init(py, || Py::new(py, NoDefault))
        .map(|obj| obj.clone_ref(py))
}