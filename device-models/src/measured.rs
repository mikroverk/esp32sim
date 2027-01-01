//! Observe conversions on a directly constructed sensor model. The value is decoded from the
//! model's data bytes, including quantisation; a staged host value waits for a guest conversion.
//! A conversion is not proof that firmware read or accepted the result (e.g. passed CRC).
//! BMP280 normal mode approximates periodic conversions at the start of each guest data-read
//! transaction; it does not model elapsed conversion time. A custom board boxes and rebuilds its
//! devices on guest reset, so this API does not expose those instances to a host.

/// A sensor model whose conversions can be observed on the concrete instance.
pub trait Measured {
    /// Conversions completed since the model was built. A rebuilt model starts at zero.
    fn conversions(&self) -> u64;
    /// Channel `channel` of the last conversion, in the units the model's setter takes, decoded
    /// from what the guest reads. `None` before the first conversion, for a channel that
    /// conversion skipped, and for a channel the model does not have.
    fn measured(&self, channel: usize) -> Option<f64>;
}
