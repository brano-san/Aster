use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};

pub struct Guard(bool, std::marker::PhantomData<std::rc::Rc<()>>);

impl Guard {
    pub fn acquire() -> Self {
        let active = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) }.0 != 0;
        if !active { tracing::warn!("could not prevent idle sleep"); }
        Self(active, std::marker::PhantomData)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if self.0 && unsafe { SetThreadExecutionState(ES_CONTINUOUS) }.0 == 0 {
            tracing::warn!("could not restore idle sleep");
        }
    }
}
