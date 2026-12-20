//! A value the engine stores on a figure object (`UserData`, ROI callbacks,
//! listeners and stored properties). The figure model never looks inside: the
//! engine creates and reads it (always its own `Value`), so the model does not
//! name the engine's value type.
use std::any::Any;
use std::fmt;
use std::sync::Arc;

/// Any `'static` value that can be shown, shared and sent between threads.
pub trait HostData: Any + fmt::Debug + Send + Sync {}
impl<T: Any + fmt::Debug + Send + Sync> HostData for T {}

/// Shared immutable holder. A clone shares the value; the holder is never
/// changed in place (the engine replaces it), so sharing equals copying.
#[derive(Clone)]
pub struct HostValue(Arc<dyn HostData>);

impl HostValue {
    pub fn new<T: HostData>(value: T) -> Self {
        Self(Arc::new(value))
    }
    /// The stored value. Panics when it is not a `T`: the engine creates every
    /// holder with its one value type.
    pub fn get<T: Any>(&self) -> &T {
        let any: &dyn Any = &*self.0;
        any.downcast_ref().expect("HostValue holds another type")
    }
}

/// Shows the stored value, exactly as the value's own `Debug`.
impl fmt::Debug for HostValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}
