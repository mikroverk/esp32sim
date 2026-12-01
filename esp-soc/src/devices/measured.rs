//! What a sensor model last told the firmware, for a host that shows it next to the value it
//! set: a slider in a UI, or a test checking that a driver really read a new sample.
//!
//! A conversion is counted when its result lands in the bytes the guest reads, which in these
//! models is the write that starts it. `measured` decodes those bytes the way a driver does, so it
//! carries the part's quantisation and stays put when the host stages a new reading until the
//! firmware converts again. Nothing here runs unless a host asks.

/// A sensor model whose conversions a host can observe.
pub trait Measured {
    /// Conversions completed since the model was built.
    fn conversions(&self) -> u64;
    /// Channel `channel` of the last conversion, in the units the model's setter takes, decoded
    /// from what the guest reads. `None` before the first conversion, for a channel that
    /// conversion skipped, and for a channel the model does not have.
    fn measured(&self, channel: usize) -> Option<f64>;
}
