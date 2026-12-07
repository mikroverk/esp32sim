//! The flash array as a file: the whole chip's flash, so what the guest stores there — NVS, otadata,
//! calibration, a filesystem — is still there when the next run starts.
//!
//! The file is always exactly the configured flash size. A file that is longer than the flash is
//! refused (it cannot be a dump of this chip), a shorter one is padded with [`ERASED`], the value an
//! unwritten flash cell reads as; padding with zeros would make the missing part look like data.
//!
//! Writing goes through a temporary file beside the target and a rename, so a run that is killed
//! while writing leaves the previous image intact instead of a half-written one (and its temporary
//! file, `.<name>.<pid>.tmp`, which is never read back). A target that is a symlink is followed: the
//! file it points to gets the image and the link stays.
//!
//! Native hosts only: the temporary file is named after `std::process::id()`, which panics on
//! `wasm32-unknown-unknown`. The web build keeps its flash in memory and never calls [`write`].

use std::io::Write;
use std::path::{Path, PathBuf};

/// What a flash cell reads as that has never been written.
pub const ERASED: u8 = 0xff;

/// The whole flash as the guest left it, for a file the next run boots from: what its erases and
/// programs left in the array, with the bytes the emulator patched in (`SocBus::flash_patch`, the
/// `--ble` trampoline) put back. `None` when the model cannot report its whole array.
pub fn guest_image<B: crate::SocBus + ?Sized>(bus: &B) -> Option<Vec<u8>> {
    let mut image = bus.read_flash(0, bus.flash_len())?.to_vec();
    if let Some((off, original)) = bus.flash_patch() {
        image.get_mut(off..off + original.len())?.copy_from_slice(original);
    }
    Some(image)
}

/// Read a flash image for a `size`-byte flash, padded with [`ERASED`] to exactly `size` bytes.
pub fn read(path: &Path, size: usize) -> Result<Vec<u8>, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if data.len() > size {
        return Err(format!("{}: {} bytes, larger than the {} byte flash (--flash-mb)", path.display(), data.len(), size));
    }
    let mut image = vec![ERASED; size];
    image[..data.len()].copy_from_slice(&data);
    Ok(image)
}

/// Write `image` to `path` atomically: a temporary file in the same directory, flushed, then renamed
/// over the target. `path`'s directory must exist; the temporary file is removed on failure. A target
/// that exists keeps its permissions: the image holds NVS, and NVS holds the guest's WiFi password.
pub fn write(path: &Path, image: &[u8]) -> Result<(), String> {
    let resolved = resolve(path);
    let path = resolved.as_path();
    let file_name = path.file_name().ok_or_else(|| format!("{}: not a file name", path.display()))?;
    let dir = match path.parent() { Some(d) if !d.as_os_str().is_empty() => d, _ => Path::new(".") };
    let tmp = temporary(dir, &file_name.to_string_lossy());
    let keep = std::fs::metadata(path).ok().map(|m| m.permissions());
    let result = write_file(&tmp, image, keep).and_then(|()| std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display())));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return result;
    }
    sync_dir(dir);
    Ok(())
}

/// Whether [`write`] can put an image at `path`: its directory exists and takes a new file. Checked
/// before a run, so a typo in the path does not cost the whole run.
pub fn check_writable(path: &Path) -> Result<(), String> {
    let resolved = resolve(path);
    let path = resolved.as_path();
    let file_name = path.file_name().ok_or_else(|| format!("{}: not a file name", path.display()))?;
    if path.is_dir() { return Err(format!("{}: is a directory", path.display())); }
    let dir = match path.parent() { Some(d) if !d.as_os_str().is_empty() => d, _ => Path::new(".") };
    let tmp = temporary(dir, &file_name.to_string_lossy());
    std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let _ = std::fs::remove_file(&tmp);
    Ok(())
}

/// The file a symlink points to, so the rename replaces that file and not the link. A path that does
/// not resolve (no file yet, a dangling link) is used as it is.
fn resolve(path: &Path) -> PathBuf {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        if let Ok(target) = std::fs::canonicalize(path) { return target; }
    }
    path.to_path_buf()
}

fn temporary(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!(".{}.{}.tmp", name, std::process::id()))
}

fn write_file(path: &Path, image: &[u8], permissions: Option<std::fs::Permissions>) -> Result<(), String> {
    let mut file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // Before the data, so the image is never readable by more than the target was.
    if let Some(p) = permissions { file.set_permissions(p).map_err(|e| format!("{}: {e}", path.display()))?; }
    file.write_all(image).map_err(|e| format!("{}: {e}", path.display()))?;
    file.sync_all().map_err(|e| format!("{}: {e}", path.display()))
}

/// Make the rename durable. Not every platform can open a directory; there the rename is still atomic.
fn sync_dir(dir: &Path) {
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("esp-soc-flash-{}-{name}", std::process::id()))
    }

    #[test]
    fn a_round_trip_returns_the_same_bytes_at_the_configured_size() {
        let dir = scratch("round-trip");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("flash.bin");
        let mut image = vec![ERASED; 4096];
        image[0x100..0x109].copy_from_slice(b"persisted");
        write(&path, &image).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 4096);
        assert_eq!(read(&path, 4096).unwrap(), image);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_short_file_is_padded_with_erased_cells_not_zeros() {
        let dir = scratch("pad");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("short.bin");
        std::fs::write(&path, [0x01, 0x02, 0x03]).unwrap();
        let image = read(&path, 8).unwrap();
        assert_eq!(image, [0x01, 0x02, 0x03, 0xff, 0xff, 0xff, 0xff, 0xff]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_empty_file_is_a_fresh_flash() {
        let dir = scratch("empty");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("empty.bin");
        std::fs::write(&path, []).unwrap();
        assert_eq!(read(&path, 16).unwrap(), vec![ERASED; 16]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_larger_than_the_flash_is_refused() {
        let dir = scratch("too-large");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("large.bin");
        std::fs::write(&path, vec![0; 17]).unwrap();
        let error = read(&path, 16).unwrap_err();
        assert!(error.contains("larger than the 16 byte flash"), "{error}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_file_is_an_error_not_a_fresh_flash() {
        let dir = scratch("missing");
        std::fs::create_dir_all(&dir).unwrap();
        let error = read(&dir.join("absent.bin"), 16).unwrap_err();
        assert!(error.contains("absent.bin"), "{error}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writing_replaces_the_old_image_and_leaves_no_temporary_file() {
        let dir = scratch("replace");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("flash.bin");
        write(&path, &[0x11; 4]).unwrap();
        write(&path, &[0x22; 4]).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), [0x22; 4]);
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [path.file_name().unwrap().to_owned()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_target_in_a_missing_directory_is_refused_before_the_run() {
        let dir = scratch("check");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(check_writable(&dir.join("flash.bin")).is_ok());
        assert!(check_writable(&dir.join("nodir").join("flash.bin")).is_err());
        assert!(check_writable(&dir).is_err(), "a directory is not a flash file");
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert!(left.is_empty(), "the check leaves no file behind");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn writing_keeps_the_permissions_of_the_file_it_replaces() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("mode");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("flash.bin");
        write(&path, &[0x11; 4]).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        write(&path, &[0x22; 4]).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn writing_through_a_symlink_updates_the_file_it_points_to() {
        let dir = scratch("symlink");
        std::fs::create_dir_all(dir.join("real")).unwrap();
        let (real, link) = (dir.join("real/flash.bin"), dir.join("flash.bin"));
        write(&real, &[0x11; 4]).unwrap();
        std::os::unix::fs::symlink("real/flash.bin", &link).unwrap();
        check_writable(&link).unwrap();
        write(&link, &[0x22; 4]).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the link stays a link");
        assert_eq!(std::fs::read(&real).unwrap(), [0x22; 4]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_temporary_file_from_a_killed_run_is_not_read_back() {
        let dir = scratch("stale-temp");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("flash.bin");
        write(&path, &[0x33; 4]).unwrap();
        // as a run killed mid-write would leave it
        std::fs::write(temporary(&dir, "flash.bin"), [0x44; 4]).unwrap();
        assert_eq!(read(&path, 4).unwrap(), [0x33; 4]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
