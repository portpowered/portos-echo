use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{FileTypeExt as _, MetadataExt as _},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use echo_boot::Result;
use echo_core_api::{Clock, SystemClock};
use rustix::{
    fs::{XattrFlags, fchown, fgetxattr, fsetxattr},
    mount::{MountFlags, mount_remount},
    process::{Gid, Uid, geteuid, getuid},
};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    runtime::{Builder, Runtime},
};

use super::{
    Request,
    files::{self, Files, Owner},
    policy::{self, Tool},
    transaction::{self, RebootFailure, Service, Step, System, Volume},
};

const DEADLINE: Duration = Duration::from_secs(10);
const POLICY_DEADLINE: Duration = Duration::from_secs(30);

pub(super) struct Android {
    runtime: Runtime,
    /// Block devices whose read-only mark this installer cleared, to put back
    /// once their volume is read-only again.
    cleared: Vec<(Volume, PathBuf)>,
}

pub(super) fn run(request: Request<'_>) -> Result<String> {
    if !(cfg!(target_os = "android") && getuid().is_root() && geteuid().is_root()) {
        return Err("requires Android root");
    }
    let root = Path::new("/");
    let files = Files {
        root,
        root_uid: 0,
        set_owner,
    };
    let mut android = Android::open()?;
    match request {
        Request::Activate(input) => transaction::run(&files, &mut android, input).map(str::to_owned),
        Request::Lifecycle(action, reboot) => transaction::lifecycle::run_public(&files, &mut android, action, reboot),
    }
}

pub(super) fn set_owner(file: &File, Owner(uid, gid): Owner) -> Result<()> {
    fchown(file, Some(Uid::from_raw(uid)), Some(Gid::from_raw(gid))).map_err(|_| "set install ownership")
}

impl Android {
    pub(super) fn open() -> Result<Self> {
        let android = Self {
            runtime: Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "open installer command loop")?,
            cleared: Vec::new(),
        };
        let model = android.property("ro.product.device")?;
        let build = android.property("ro.build.display.id")?;
        if model != "athena" || !matches!(build.trim(), "PS75751.7809N" | "PS75741.7080N") {
            return Err("unsupported Athena firmware");
        }
        let enforcing = fs::read_to_string("/sys/fs/selinux/enforce").map_err(|_| "inspect SELinux enforcement")?;
        if enforcing.trim() != "1" {
            return Err("A2 requires enforcing SELinux");
        }
        Ok(android)
    }

    pub(super) fn restore_alexa(&self) -> Result<()> {
        let boot = Path::new("/data/local/echo/bin/boot");
        self.command(
            boot,
            &[Path::new("__boot-launch"), Path::new("restore-alexa")],
            4096,
            POLICY_DEADLINE,
            "restore A2 Alexa and Wi-Fi effects",
        )
        .map(drop)
    }

    fn property(&self, key: &str) -> Result<String> {
        let value = self.command(
            Path::new("/system/bin/getprop"),
            &[Path::new(key)],
            1024,
            DEADLINE,
            "read Android property",
        )?;
        Ok(value.trim().to_owned())
    }

    fn blockdev(&self, option: &str, device: &Path) -> Result<()> {
        self.command(
            Path::new("/system/bin/blockdev"),
            &[Path::new(option), device],
            1024,
            DEADLINE,
            "set Athena block device read-only mark",
        )
        .map(drop)
    }

    fn command(
        &self,
        tool: &Path,
        args: &[&Path],
        limit: u64,
        deadline: Duration,
        failure: &'static str,
    ) -> Result<String> {
        self.runtime.block_on(async {
            let mut child = Command::new(tool)
                .args(args)
                .env_clear()
                .env("PATH", "/system/bin:/system/xbin:/vendor/bin")
                .env("ANDROID_ROOT", "/system")
                .env("ANDROID_DATA", "/data")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|_| failure)?;
            let output = child.stdout.take().ok_or(failure)?;
            let mut buffer = String::new();
            let mut reader = output.take(limit + 1);
            let exchange = async {
                reader.read_to_string(&mut buffer).await.map_err(|_| failure)?;
                if buffer.len() as u64 > limit || !child.wait().await.map_err(|_| failure)?.success() {
                    return Err(failure);
                }
                Ok(buffer)
            };
            if let Ok(Ok(buffer)) = tokio::time::timeout(deadline, exchange).await {
                Ok(buffer)
            } else {
                let _ = child.kill().await;
                Err(failure)
            }
        })
    }
}

impl Tool for Android {
    fn verify_policy_tool(&self, files: &Files<'_>, path: &Path) -> Result<()> {
        policy::verify_policy_tool(files, path)
    }

    fn policy(&mut self, tool: &Path, args: &[&Path], print: bool) -> Result<String> {
        let cap = if print { 32 * 1024 * 1024 } else { 4096 };
        self.command(tool, args, cap, POLICY_DEADLINE, "apply Athena policy")
    }
}

impl System for Android {
    fn readonly(&mut self, volume: Volume) -> Result<bool> {
        Ok(mount_state(volume)?.flags.contains(MountFlags::RDONLY))
    }

    fn remount(&mut self, volume: Volume, readonly: bool) -> Result<()> {
        let mount = mount_state(volume)?;
        let mut flags = mount.flags;
        flags.set(MountFlags::RDONLY, readonly);
        if mount_remount(&mount.target, flags, "").is_err() {
            // Athena marks its vendor partition read-only in the block layer,
            // and the kernel refuses a writable remount while it is. Clear the
            // mark, as AOSP's adb remount and the fork's otatool do, and retry.
            if readonly {
                return Err("remount Athena volume");
            }
            let device = block_device(&mount.device)?;
            self.blockdev("--setrw", &device)?;
            self.cleared.push((volume, device));
            mount_remount(&mount.target, flags, "").map_err(|_| "remount Athena volume")?;
        }
        if self.readonly(volume)? != readonly {
            return Err("verify Athena remount");
        }
        if readonly && let Some(index) = self.cleared.iter().position(|(cleared, _)| *cleared == volume) {
            // Best effort: the next boot marks the device read-only again.
            let (_, device) = self.cleared.remove(index);
            let _ = self.blockdev("--setro", &device);
        }
        Ok(())
    }

    fn service(&mut self, name: &'static str) -> Result<Service> {
        match self.property(&format!("init.svc.{name}"))?.as_str() {
            "running" => Ok(Service::Running),
            "stopped" => Ok(Service::Stopped),
            "" => Ok(Service::Absent),
            _ => Err("unknown legacy init service state"),
        }
    }

    fn set_service(&mut self, name: &'static str, state: Service) -> Result<()> {
        let action = match state {
            Service::Running => "ctl.start",
            Service::Stopped => "ctl.stop",
            Service::Absent => return Err("cannot change missing init service"),
        };
        let _output = self.command(
            Path::new("/system/bin/setprop"),
            &[Path::new(action), Path::new(name)],
            1024,
            DEADLINE,
            "change legacy init service",
        )?;
        let deadline = SystemClock.now().monotonic + DEADLINE;
        while SystemClock.now().monotonic < deadline {
            if self.service(name) == Ok(state) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("legacy init service did not settle")
    }

    fn label(&mut self, path: &Path, original: Option<&Path>) -> Result<()> {
        use rustix::fs::CWD;
        let mut buffer = [0; 512];
        let context = if let Some(original) = original {
            let input = files::read_at(CWD, original)?;
            let length = fgetxattr(&input, "security.selinux", &mut buffer[..]).map_err(|_| "read policy context")?;
            &buffer[..length]
        } else {
            b"u:object_r:system_file:s0\0"
        };
        let target = files::read_at(CWD, path)?;
        fsetxattr(&target, "security.selinux", context, XattrFlags::empty()).map_err(|_| "set install file context")?;
        target.sync_all().map_err(|_| "sync install file context")
    }

    fn reboot(&mut self) -> std::result::Result<(), RebootFailure> {
        self.runtime.block_on(async {
            let rejected = RebootFailure::Rejected("submit reboot");
            let mut child = Command::new("/system/bin/reboot")
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|_| rejected)?;
            match tokio::time::timeout(DEADLINE, child.wait()).await {
                Ok(Ok(status)) if status.success() => Ok(()),
                Ok(Ok(status)) if status.code().is_some() => Err(RebootFailure::Rejected("submit reboot")),
                _ => Err(RebootFailure::Unknown),
            }
        })
    }

    fn step(&mut self, step: Step, restoring: bool) -> Result<()> {
        let status = if restoring { "restored" } else { "completed" };
        let _ = writeln!(std::io::stderr(), "echo-bridge install: {status} {step:?}");
        Ok(())
    }
}

struct Mount {
    target: String,
    flags: MountFlags,
    /// `major:minor` of the mounted block device, from mountinfo.
    device: String,
}

fn mount_state(volume: Volume) -> Result<Mount> {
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
        device: device.to_owned(),
    })
}

/// The `/dev/block` node of the mounted device `major:minor`, named by its
/// sysfs uevent and checked to be that very block device.
fn block_device(number: &str) -> Result<PathBuf> {
    let (major, minor) = device_number(number).ok_or("unsupported Athena mounts")?;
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
mod tests {
    use super::*;

    // As read on an Athena running the fork: `/` and `/vendor` are read-only.
    const ATHENA: &str = concat!(
        "14 0 179:21 / / ro,relatime shared:1 - ext4 /dev/root ro,seclabel,block_validity\n",
        "21 14 179:12 / /vendor ro,relatime shared:15 - ext4 /dev/block/by-name/vendor ro,seclabel\n",
        "31 14 179:23 / /data rw,nosuid,nodev,noatime shared:18 - ext4 /dev/block/by-name/userdata rw,seclabel\n",
    );

    #[test]
    fn athena_mounts_name_their_block_devices() {
        let system = parse_mount(ATHENA, Volume::System).unwrap();
        assert_eq!((system.target.as_str(), system.device.as_str()), ("/", "179:21"));
        assert!(system.flags.contains(MountFlags::RDONLY));
        let vendor = parse_mount(ATHENA, Volume::Vendor).unwrap();
        assert_eq!((vendor.target.as_str(), vendor.device.as_str()), ("/vendor", "179:12"));
        assert!(vendor.flags.contains(MountFlags::RDONLY | MountFlags::RELATIME));
        assert!(parse_mount("31 14 179:23 / /data rw - ext4 x rw\n", Volume::Vendor).is_err());
    }

    #[test]
    fn block_device_names_come_only_from_a_plain_devname() {
        assert_eq!(device_number("179:12"), Some((179, 12)));
        assert_eq!(device_number("179"), None);
        assert_eq!(device_number("a:12"), None);
        let uevent = "MAJOR=179\nMINOR=12\nDEVNAME=mmcblk1p12\nDEVTYPE=partition\nPARTNAME=vendor\n";
        assert_eq!(device_name(uevent), Some("mmcblk1p12"));
        assert_eq!(device_name("DEVNAME=../sda\n"), None);
        assert_eq!(device_name("DEVNAME=\n"), None);
        assert_eq!(device_name("MAJOR=179\n"), None);
    }
}
