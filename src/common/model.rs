use pyo3::{
    Bound, Py, PyAny, PyResult, PyTraverseError, PyVisit, Python, intern,
    prelude::{PyAnyMethods, pyclass, pymethods},
    types::{PyTuple, PyType},
};

use crate::{common::structures::layout::ClassLayout, constants::MODEL_INFO_ATTRIBUTE};

#[pyclass(frozen, module = "rune.rune", name = "_ModelInfo")]
pub(crate) struct ModelInfo {
    #[pyo3(get)]
    pub(crate) fields: Py<PyTuple>,
    #[pyo3(get)]
    pub(crate) encode_fields: Py<PyTuple>,
    #[pyo3(get)]
    pub(crate) defaults: Py<PyTuple>,
    #[pyo3(get)]
    pub(crate) config: Py<PyAny>,
    pub(crate) layout: Py<ClassLayout>,
}

#[pymethods]
impl ModelInfo {
    fn __traverse__(&self, visit: PyVisit<'_>) -> Result<(), PyTraverseError> {
        visit.call(&self.fields)?;
        visit.call(&self.encode_fields)?;
        visit.call(&self.defaults)?;
        visit.call(&self.config)?;
        visit.call(&self.layout)?;
        Ok(())
    }
}

impl ModelInfo {
    pub(crate) fn len(&self) -> usize {
        self.layout.get().len()
    }

    pub(crate) fn field_types<'py>(
        &self,
        py: Python<'py>,
        resolve: impl FnOnce() -> PyResult<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.layout.get().field_types(py, resolve)
    }
}

pub(crate) fn own_model_info<'py>(
    ty: &Bound<'py, PyType>,
) -> PyResult<Option<Bound<'py, ModelInfo>>> {
    let py = ty.py();

    let Some(info) = ty.getattr_opt(intern!(py, MODEL_INFO_ATTRIBUTE))? else {
        return Ok(None);
    };

    let Ok(info) = info.cast_into::<ModelInfo>() else {
        return Ok(None);
    };

    Ok((info.get().layout.get().owner == ty.as_ptr() as usize).then_some(info))
}
