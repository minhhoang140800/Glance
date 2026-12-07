//! Machine metrics: CPU load, memory, CPU and GPU temperature.
//! CONTRACT (used by the app, keep stable):

mod cpu;
mod dll;
mod gpu;
mod pawnio;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Memory {
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub installed_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TempSource {
    Ok,
    NeedsAdmin,
    NeedsDriver,
    Unsupported,
}

pub struct Sensors {
    cpu_load: cpu::Load,
    installed_bytes: Option<u64>,
    cpu_temp: Result<pawnio::CpuTemp, TempSource>,
    cpu_source: TempSource,
    gpu_temp: gpu::GpuTemp,
    gpu_source: TempSource,
    /// Last time the GPU was looked up again because it gave no reading.
    gpu_reopened: std::time::Instant,
}

impl Sensors {
    pub fn new() -> Self {
        let cpu_temp = pawnio::CpuTemp::open();
        let cpu_source = cpu_temp.as_ref().err().copied().unwrap_or(TempSource::Ok);
        let gpu_temp = gpu::GpuTemp::open();
        let gpu_source = if gpu_temp.has_backend() {
            TempSource::Ok
        } else {
            TempSource::Unsupported
        };
        Self {
            cpu_load: cpu::Load::new(),
            installed_bytes: cpu::installed_memory(),
            cpu_temp,
            cpu_source,
            gpu_temp,
            gpu_source,
            gpu_reopened: std::time::Instant::now(),
        }
    }

    /// Percent 0..100, same meaning as Task Manager. First call may return None (needs two samples).
    pub fn cpu_load(&mut self) -> Option<f32> {
        self.cpu_load.read()
    }

    pub fn memory(&mut self) -> Option<Memory> {
        cpu::memory(self.installed_bytes?)
    }

    /// Hottest CPU package/core temperature in degrees C.
    pub fn cpu_temp(&mut self) -> Option<f32> {
        let sensor = self.cpu_temp.as_mut().ok()?;
        let reading = sensor.read();
        self.cpu_source = reading.as_ref().err().copied().unwrap_or(TempSource::Ok);
        reading.ok()
    }

    pub fn cpu_temp_source(&self) -> TempSource {
        self.cpu_source
    }

    /// Temperature of the main (discrete if present) GPU in degrees C.
    pub fn gpu_temp(&mut self) -> Option<f32> {
        let mut temperature = self.gpu_temp.read();
        // The driver may not be ready when Glance starts with Windows: look the GPU up again each minute.
        if temperature.is_none() && self.gpu_reopened.elapsed() >= std::time::Duration::from_secs(60) {
            self.gpu_reopened = std::time::Instant::now();
            self.gpu_temp = gpu::GpuTemp::open();
            temperature = self.gpu_temp.read();
        }
        self.gpu_source = if temperature.is_some() {
            TempSource::Ok
        } else {
            TempSource::Unsupported
        };
        temperature
    }

    /// One line for the log: which GPU is read and which backends opened.
    pub fn gpu_info(&self) -> String {
        self.gpu_temp.describe()
    }

    pub fn gpu_temp_source(&self) -> TempSource {
        self.gpu_source
    }
}

impl Default for Sensors {
    fn default() -> Self {
        Self::new()
    }
}
