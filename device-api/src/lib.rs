//! The interface between a bus controller and the devices on its bus. A device model needs only this
//! crate, not a chip or a controller, so other simulators can use the same models.
//!
//! The interface carries the most detail any controller uses. New detail is a method with a default,
//! so existing models keep compiling; a controller that cannot use a detail ignores it.

/// A device on an I2C bus, called by the controller once per address, byte and STOP.
pub trait I2cDevice {
    /// Current 7-bit address, sampled after each data write. Defaults to the attached address.
    fn address(&self, configured: u8) -> u8 { configured }
    /// Match the address and start the transfer; override for aliases or general calls.
    fn start_address(&mut self, configured: u8, address: u8, read: bool) -> bool {
        self.address(configured) == address && self.start(read)
    }
    /// Optional physical (SDA, SCL) attachment. None keeps controller-only addressing.
    fn pins(&self) -> Option<(u8, u8)> { None }
    /// Address phase: the master addressed this device for a read (`read`) or a write. Return ACK.
    fn start(&mut self, _read: bool) -> bool { true }
    /// One data byte from the master. Return ACK.
    fn write(&mut self, b: u8) -> bool;
    /// One data byte to the master.
    fn read(&mut self) -> u8;
    fn stop(&mut self) {}
    /// Nanoseconds the device holds SCL low after the byte just exchanged (address, write or read),
    /// before the master's next clock. Asked after each of those callbacks by the scheduled controller
    /// (S3/C3/C6/P4/S31); the classic ESP32's synchronous one ignores it. Zero keeps the byte schedule.
    fn stretch_ns(&mut self) -> u64 { 0 }
    /// Nanoseconds the device holds SCL low after the eighth bit of the byte it just received (address or
    /// write), before the ACK clock: the SCD30's stretch (Interface Description v1.0 §1.1). The ACK the
    /// callback returned reaches the master after the hold. Asked after `start`/`write` by the scheduled
    /// controller, before `stretch_ns`; not after a read, whose ACK is the master's. Zero keeps the byte schedule.
    fn stretch_before_ack_ns(&mut self) -> u64 { 0 }
}
