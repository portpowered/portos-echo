use super::*;

// As read on an Athena running the fork: `/` and `/vendor` are read-only.
const ATHENA: &str = concat!(
    "14 0 179:21 / / ro,relatime shared:1 - ext4 /dev/root ro,seclabel,block_validity\n", // lint-rules: allow-literal mountinfo device numbers, not network addresses
    "21 14 179:12 / /vendor ro,relatime shared:15 - ext4 /dev/block/by-name/vendor ro,seclabel\n", // lint-rules: allow-literal mountinfo device numbers, not network addresses
    "31 14 179:23 / /data rw,nosuid,nodev,noatime shared:18 - ext4 /dev/block/by-name/userdata rw,seclabel\n", // lint-rules: allow-literal mountinfo device numbers, not network addresses
);

/// Vendor as on Athena: mounted read-only on a block device marked read-only.
struct Fake {
    readonly: bool,
    marked: bool,
    /// The kernel refuses a writable remount even with the mark cleared.
    refuse: bool,
    calls: Vec<String>,
}

impl Fake {
    fn athena() -> Self {
        Self {
            readonly: true,
            marked: true,
            refuse: false,
            calls: Vec::new(),
        }
    }
}

impl Kernel for Fake {
    fn mount(&mut self, volume: Volume) -> Result<Mount> {
        let mut mount = parse_mount(ATHENA, volume)?;
        mount.flags.set(MountFlags::RDONLY, self.readonly);
        Ok(mount)
    }

    fn remount(&mut self, target: &str, flags: MountFlags) -> Result<()> {
        let readonly = flags.contains(MountFlags::RDONLY);
        self.calls
            .push(format!("remount {target} {}", if readonly { "ro" } else { "rw" }));
        if !readonly && (self.marked || self.refuse) {
            return Err("refused");
        }
        self.readonly = readonly;
        Ok(())
    }

    fn marked(&mut self, device: (u32, u32)) -> Result<bool> {
        assert_eq!(device, (179, 12));
        self.calls.push(format!("marked {}", self.marked));
        Ok(self.marked)
    }

    fn block_device(&mut self, device: (u32, u32)) -> Result<PathBuf> {
        assert_eq!(device, (179, 12));
        Ok(PathBuf::from("/dev/block/mmcblk1p12"))
    }

    fn set_mark(&mut self, device: &Path, readonly: bool) -> Result<()> {
        assert!(!readonly || self.readonly, "a mark set under a writable mount");
        self.calls.push(format!(
            "blockdev --set{} {}",
            if readonly { "ro" } else { "rw" },
            device.display()
        ));
        self.marked = readonly;
        Ok(())
    }
}

#[test]
fn athena_mounts_name_their_block_devices() {
    let system = parse_mount(ATHENA, Volume::System).unwrap();
    assert_eq!((system.target.as_str(), system.device), ("/", (179, 21)));
    assert!(system.flags.contains(MountFlags::RDONLY));
    let vendor = parse_mount(ATHENA, Volume::Vendor).unwrap();
    assert_eq!((vendor.target.as_str(), vendor.device), ("/vendor", (179, 12)));
    assert!(vendor.flags.contains(MountFlags::RDONLY | MountFlags::RELATIME));
    assert!(parse_mount("31 14 179:23 / /data rw - ext4 x rw\n", Volume::Vendor).is_err()); // lint-rules: allow-literal mountinfo device numbers, not network addresses
    assert!(parse_mount("21 14 179 / /vendor ro - ext4 x ro\n", Volume::Vendor).is_err());
}

#[test]
fn block_device_names_come_only_from_a_plain_devname() {
    assert_eq!(device_number("179:12"), Some((179, 12))); // lint-rules: allow-literal mountinfo device numbers, not network addresses
    assert_eq!(device_number("179"), None);
    assert_eq!(device_number("a:12"), None); // lint-rules: allow-literal mountinfo device numbers, not network addresses
    let uevent = "MAJOR=179\nMINOR=12\nDEVNAME=mmcblk1p12\nDEVTYPE=partition\nPARTNAME=vendor\n";
    assert_eq!(device_name(uevent), Some("mmcblk1p12"));
    assert_eq!(device_name("DEVNAME=../sda\n"), None);
    assert_eq!(device_name("DEVNAME=by-name/vendor\n"), None);
    assert_eq!(device_name("DEVNAME=\n"), None);
    assert_eq!(device_name("MAJOR=179\n"), None);
}

#[test]
fn block_device_refuses_a_node_that_is_not_that_device() {
    // No sysfs entry for an impossible device number.
    assert!(block_device((4095, 1_048_575)).is_err());
}

#[test]
fn a_marked_volume_is_cleared_remounted_and_marked_again_once_read_only() {
    let mut kernel = Fake::athena();
    let mut marks = Marks::default();
    marks.remount(&mut kernel, Volume::Vendor, false).unwrap();
    assert!(!kernel.readonly && !kernel.marked);
    marks.remount(&mut kernel, Volume::Vendor, true).unwrap();
    assert!(kernel.readonly && kernel.marked && marks.0.is_empty());
    assert_eq!(
        kernel.calls,
        [
            "remount /vendor rw",
            "marked true",
            "blockdev --setrw /dev/block/mmcblk1p12",
            "remount /vendor rw",
            "remount /vendor ro",
            "blockdev --setro /dev/block/mmcblk1p12",
        ]
    );
}

#[test]
fn a_remount_that_fails_after_clearing_the_mark_puts_it_back() {
    let mut kernel = Fake {
        refuse: true,
        ..Fake::athena()
    };
    let mut marks = Marks::default();
    assert_eq!(
        marks.remount(&mut kernel, Volume::Vendor, false),
        Err("remount Athena volume")
    );
    assert!(kernel.readonly && kernel.marked && marks.0.is_empty());
    assert_eq!(
        kernel.calls,
        [
            "remount /vendor rw",
            "marked true",
            "blockdev --setrw /dev/block/mmcblk1p12",
            "remount /vendor rw",
            "blockdev --setro /dev/block/mmcblk1p12",
        ]
    );
}

#[test]
fn an_exit_with_the_volume_still_writable_returns_it_and_its_mark() {
    let mut kernel = Fake::athena();
    let mut marks = Marks::default();
    marks.remount(&mut kernel, Volume::Vendor, false).unwrap();
    // The installer stops here: an error, or an unwind through `Drop`.
    marks.restore_all(&mut kernel);
    assert!(kernel.readonly && kernel.marked && marks.0.is_empty());
    assert_eq!(
        kernel.calls[4..],
        ["remount /vendor ro", "blockdev --setro /dev/block/mmcblk1p12"]
    );
}

#[test]
fn an_unmarked_volume_is_remounted_without_touching_any_block_device() {
    let mut kernel = Fake {
        marked: false,
        ..Fake::athena()
    };
    let mut marks = Marks::default();
    marks.remount(&mut kernel, Volume::Vendor, false).unwrap();
    marks.remount(&mut kernel, Volume::Vendor, true).unwrap();
    marks.restore_all(&mut kernel);
    assert_eq!(kernel.calls, ["remount /vendor rw", "remount /vendor ro"]);
}

#[test]
fn a_refusal_on_an_unmarked_device_leaves_every_block_device_alone() {
    let mut kernel = Fake {
        marked: false,
        refuse: true,
        ..Fake::athena()
    };
    let mut marks = Marks::default();
    assert_eq!(
        marks.remount(&mut kernel, Volume::Vendor, false),
        Err("remount Athena volume")
    );
    marks.restore_all(&mut kernel);
    assert_eq!(kernel.calls, ["remount /vendor rw", "marked false"]);
}
