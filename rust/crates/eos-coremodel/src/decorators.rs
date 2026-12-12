//! `akkudoktoreos/core/decorators.py`: `classproperty`, a read-only property of a class.

use crate::error::{PyError, PyResult};

/// `classproperty(fget)`: a descriptor whose `__get__` calls `fget` with the owner class.
///
/// `C` is what Python passes as the class: the type that describes the owner (a subclass
/// passes its own).
pub struct ClassProperty<C, T> {
    fget: Option<fn(&C) -> T>,
}

/// What `classproperty.__get__` returns.
#[derive(Debug, Clone, PartialEq)]
pub enum ClassGet<T> {
    /// The descriptor itself (`__get__` without an owner class).
    Descriptor,
    /// `fget(owner_cls)`.
    Value(T),
}

impl<C, T> ClassProperty<C, T> {
    /// `classproperty(fget)`; `None` stands for `fget=None`.
    #[must_use]
    pub fn new(fget: Option<fn(&C) -> T>) -> Self {
        Self { fget }
    }

    /// `classproperty.__get__(instance, owner_cls)`: the instance is not used.
    ///
    /// # Errors
    ///
    /// `RuntimeError` if `fget` is `None` and an owner is given.
    pub fn get(&self, owner_cls: Option<&C>) -> PyResult<ClassGet<T>> {
        let Some(owner) = owner_cls else {
            return Ok(ClassGet::Descriptor);
        };
        let Some(fget) = self.fget else {
            return Err(PyError::new(
                "RuntimeError",
                "'fget' not defined when `__get__` is called",
            ));
        };
        Ok(ClassGet::Value(fget(owner)))
    }
}
