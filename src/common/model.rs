use pyo3::{
    Bound, Py, PyAny, PyResult, PyTraverseError, PyVisit, Python, intern,
    prelude::{PyAnyMethods, pyclass, pymethods},
    pyfunction,
    types::{PyString, PyTuple, PyType},
};

use crate::{
    common::{
        runtime::finalize_record_type,
        structures::layout::{ClassLayout, finalize_class_layout},
    },
    constants::MODEL_INFO_ATTRIBUTE,
};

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

fn model_flag(config: &Bound<'_, PyAny>, name: &Bound<'_, PyAny>) -> PyResult<bool> {
    config.getattr(name.cast::<PyString>()?)?.is_truthy()
}

#[pyfunction]
pub(crate) fn _model_finalize<'py>(
    cls: &Bound<'py, PyType>,
    fields: &Bound<'py, PyTuple>,
    encode_fields: &Bound<'py, PyTuple>,
    defaults: &Bound<'py, PyTuple>,
    keyword_only: usize,
    config: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let py = cls.py();
    let layout = finalize_class_layout(cls, fields, encode_fields, defaults, keyword_only)?;
    let info = ModelInfo {
        fields: fields.clone().unbind(),
        encode_fields: encode_fields.clone().unbind(),
        defaults: defaults.clone().unbind(),
        config: config.clone().unbind(),
        layout: layout.unbind(),
    };
    cls.setattr(intern!(py, MODEL_INFO_ATTRIBUTE), Bound::new(py, info)?)?;
    let gc = model_flag(config, intern!(py, "gc"))?;
    let frozen = model_flag(config, intern!(py, "frozen"))?;
    finalize_record_type(cls, gc, frozen);
    Ok(())
}
