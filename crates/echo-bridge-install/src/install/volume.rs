//! Athena volume remounts, including the kernel's block read-only mark.
//!
//! Athena's init marks the vendor partition read-only in the block layer
//! when it mounts it, and the kernel refuses a writable remount while that
//! mark is set. AOSP's `adb remount` and the fork's otatool clear the mark
//! first. The installer does the same, only on the block device behind that
//! exact mount, and puts the mark back once the volume is read-only again,
//! whichever way the installer exits.

use std::{
    fs,
    os::unix::fs::{FileTypeExt as _, MetadataExt as _},
    path::{Path, PathBuf},
};

use echo_boot::Result;
use rustix::mount::MountFlags;

use super::transaction::Volume;

pub(super) struct Mount {
    pub(super) target: String,
    pub(super) flags: MountFlags,
    /// `(major, minor)` of the mounted block device, from mountinfo.
    pub(super) device: (u32, u32),
}

/// What a remount needs from the kernel, so tests can fake it.
pub(super) trait Kernel {
    fn mount(&mut self, volume: Volume) -> Result<Mount>;
    fn remount(&mut self, target: &str, flags: MountFlags) -> Result<()>;
    /// Whether the kernel marks the device `(major, minor)` read-only.
    fn marked(&mut self, device: (u32, u32)) -> Result<bool>;
    /// The `/dev/block` node of the mounted device `(major, minor)`.
    fn block_device(&mut self, device: (u32, u32)) -> Result<PathBuf>;
    fn set_mark(&mut self, device: &Path, readonly: bool) -> Result<()>;
}

/// Block devices whose read-only mark this installer cleared and has not yet
/// put back.
#[derive(Default)]
pub(super) struct Marks(Vec<(Volume, PathBuf)>);

impl Marks {
    pub(super) fn remount(&mut self, kernel: &mut impl Kernel, volume: Volume, readonly: bool) -> Result<()> {
        let mount = kernel.mount(volume)?;
        let mut flags = mount.flags;
        flags.set(MountFlags::RDONLY, readonly);
        if kernel.remount(&mount.target, flags).is_err() {
            if readonly {
                return Err("remount Athena volume");
            }
            self.clear_and_remount(kernel, volume, &mount, flags)?;
        }
        if kernel.mount(volume)?.flags.contains(MountFlags::RDONLY) != readonly {
            return Err("verify Athena remount");
        }
        if readonly {
            self.restore(kernel, volume);
        }
        Ok(())
    }

    fn clear_and_remount(
        &mut self,
        kernel: &mut impl Kernel,
        volume: Volume,
        mount: &Mount,
        flags: MountFlags,
    ) -> Result<()> {
        // A refusal with no mark has another cause; leave the device alone.
        if !kernel.marked(mount.device)? {
            return Err("remount Athena volume");
        }
        let device = kernel.block_device(mount.device)?;
        // Record first, so every later exit puts the mark back.
        self.0.push((volume, device.clone()));
        let cleared = kernel.set_mark(&device, false).and_then(|()| {
            kernel
                .remount(&mount.target, flags)
                .map_err(|_| "remount Athena volume")
        });
        if cleared.is_err() {
            // The volume is still read-only, so the mark can go back now.
            self.restore(kernel, volume);
        }
        cleared
    }

    /// Puts back the marks of `volume` if it is read-only. A mark is never
    /// set under a writable mount: the filesystem's next write would fail.
    fn restore(&mut self, kernel: &mut impl Kernel, volume: Volume) {
        if !kernel
            .mount(volume)
            .is_ok_and(|mount| mount.flags.contains(MountFlags::RDONLY))
        {
            return;
        }
        self.0.retain(|(marked, device)| {
            if *marked != volume {
                return true;
            }
            // Best effort: init marks the device again at the next boot.
            let _ = kernel.set_mark(device, true);
            false
        });
    }

    /// Run when the installer exits, also on error and unwind paths: a volume
    /// whose mark was cleared started read-only, so return it there first.
    pub(super) fn restore_all(&mut self, kernel: &mut impl Kernel) {
        while let Some(&(volume, _)) = self.0.first() {
            if let Ok(mount) = kernel.mount(volume)
                && !mount.flags.contains(MountFlags::RDONLY)
            {
                let _ = kernel.remount(&mount.target, mount.flags | MountFlags::RDONLY);
            }
            self.restore(kernel, volume);
            // A volume that stays writable keeps no mark; the next boot sets it.
            self.0.retain(|(marked, _)| *marked != volume);
        }
    }
}

pub(super) fn mount_state(volume: Volume) -> Result<Mount> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").map_err(|_| "read Athena mounts")?;
    parse_mount(&mountinfo, volume)
}

fn parse_mount(mountinfo: &str, volume: Volume) -> Result<Mount> {
    let prefix = match volume {
        Volume::System => "/system",
        Volume::Vendor => "/vendor",
    };
    let (device, mount, options) = mountinfo
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            let device = fields.nth(2)?;
            let mount = fields.nth(1)?;
            let flags = fields.next()?;
            ((mount == prefix) || (mount == "/" && volume == Volume::System)).then_some((device, mount, flags))
        })
        .max_by_key(|(_, mount, _)| mount.len())
        .ok_or("unsupported Athena mounts")?;
    let mut flags = MountFlags::empty();
    for option in options.split(',') {
        flags |= match option {
            "ro" => MountFlags::RDONLY,
            "nosuid" => MountFlags::NOSUID,
            "nodev" => MountFlags::NODEV,
            "noexec" => MountFlags::NOEXEC,
            "noatime" => MountFlags::NOATIME,
            "nodiratime" => MountFlags::NODIRATIME,
            "relatime" => MountFlags::RELATIME,
            "strictatime" => MountFlags::STRICTATIME,
            "lazytime" => MountFlags::LAZYTIME,
            "sync" => MountFlags::SYNCHRONOUS,
            "dirsync" => MountFlags::DIRSYNC,
            "rw" | "seclabel" => MountFlags::empty(),
            _ => return Err("unsupported Athena mount option"),
        };
    }
    Ok(Mount {
        target: mount.to_owned(),
        flags,
        device: device_number(device).ok_or("unsupported Athena mounts")?,
    })
}

pub(super) fn marked((major, minor): (u32, u32)) -> Result<bool> {
    match fs::read_to_string(format!("/sys/dev/block/{major}:{minor}/ro"))
        .map_err(|_| "inspect Athena block device")?
        .trim()
    {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err("inspect Athena block device"),
    }
}

/// The `/dev/block` node of the mounted device `(major, minor)`: named by
/// its sysfs uevent, directly under `/dev/block`, not a symlink, and the very
/// block device the mount uses.
pub(super) fn block_device((major, minor): (u32, u32)) -> Result<PathBuf> {
    let uevent = fs::read_to_string(format!("/sys/dev/block/{major}:{minor}/uevent"))
        .map_err(|_| "inspect Athena block device")?;
    let path = Path::new("/dev/block").join(device_name(&uevent).ok_or("inspect Athena block device")?);
    let meta = fs::symlink_metadata(&path).map_err(|_| "inspect Athena block device")?;
    if !meta.file_type().is_block_device()
        || (rustix::fs::major(meta.rdev()), rustix::fs::minor(meta.rdev())) != (major, minor)
    {
        return Err("unexpected Athena block device");
    }
    Ok(path)
}

fn device_number(text: &str) -> Option<(u32, u32)> {
    let (major, minor) = text.split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

fn device_name(uevent: &str) -> Option<&str> {
    uevent
        .lines()
        .find_map(|line| line.strip_prefix("DEVNAME="))
        .filter(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
}

#[cfg(test)]
mod tests;
