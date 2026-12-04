//! Machine metrics: CPU load, memory, CPU and GPU temperature.
//! CONTRACT (used by the app, keep stable):

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Memory { pub used_bytes: u64, pub total_bytes: u64, pub installed_bytes: u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TempSource { Ok, NeedsAdmin, NeedsDriver, Unsupported }

pub struct Sensors {}

impl Sensors {
    pub fn new() -> Self { Sensors {} }
    /// Percent 0..100, same meaning as Task Manager. First call may return None (needs two samples).
    pub fn cpu_load(&mut self) -> Option<f32> { None }
    pub fn memory(&mut self) -> Option<Memory> { None }
    /// Hottest CPU package/core temperature in degrees C.
    pub fn cpu_temp(&mut self) -> Option<f32> { None }
    pub fn cpu_temp_source(&self) -> TempSource { TempSource::Unsupported }
    /// Temperature of the main (discrete if present) GPU in degrees C.
    pub fn gpu_temp(&mut self) -> Option<f32> { None }
    pub fn gpu_temp_source(&self) -> TempSource { TempSource::Unsupported }
}

impl Default for Sensors { fn default() -> Self { Self::new() } }
