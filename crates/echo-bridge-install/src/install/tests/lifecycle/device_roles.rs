//! T3 role verification over a seeded `/proc`: the device role is one
//! process group, and hassmic's helpers belong to it.

use super::*;
use crate::install::host::observations::{Running, roles_in};
use echo_boot::{Role, Slot};

const SUPERVISOR: u32 = 1375;
const LEADER: u32 = 3394;
const CORE: u32 = 3397;
const DEVICE: [&str; 6] = ["current", "device", "-P", "wyoming", "-D", "-E"];

struct Proc {
    root: PathBuf,
    image: PathBuf,
}

impl Proc {
    fn new(fixture: &Fixture) -> Self {
        let root = fixture.root.path().join("proc");
        fs::create_dir(&root).unwrap();
        let image = fixture.path(format!("{START}/{}/{}", layout::BIN, layout::CURRENT));
        Self { root, image }
    }

    fn add(&self, pid: u32, parent: u32, group: u32, role: Role, argv: &[&str]) {
        let dir = self.root.join(pid.to_string());
        fs::create_dir(&dir).unwrap();
        std::os::unix::fs::symlink(&self.image, dir.join("exe")).unwrap();
        let mut cmdline = argv.join("\0");
        cmdline.push('\0');
        fs::write(dir.join("cmdline"), cmdline).unwrap();
        fs::write(
            dir.join("stat"),
            format!("{pid} (current) S {parent} {group} {group} 0 -1 4194560"),
        )
        .unwrap();
        let identity = role.identity();
        // The kernel lists supplementary groups in ascending order.
        let mut groups = identity.groups.to_vec();
        groups.sort_unstable();
        let groups: Vec<_> = groups.iter().map(u32::to_string).collect();
        let (real, effective) = (identity.real_gid, identity.effective_gid);
        let uid = identity.uid;
        fs::write(
            dir.join("status"),
            format!(
                "Name:\tcurrent\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nGid:\t{real}\t{effective}\t{effective}\t{effective}\nGroups:\t{} \n",
                groups.join(" ")
            ),
        )
        .unwrap();
        fs::create_dir(dir.join("attr")).unwrap();
        fs::write(dir.join("attr/current"), identity.domain.unwrap_or("u:r:su:s0")).unwrap();
    }

    fn device(&self, pid: u32, parent: u32, group: u32) {
        self.add(pid, parent, group, Role::Device, &DEVICE);
    }

    fn core(&self, pid: u32) {
        let config = "/data/local/echo/private/bridge.toml";
        let trace = "/data/local/echo/private/bridge.trace";
        self.add(
            pid,
            SUPERVISOR,
            pid,
            Role::Core,
            &["current", "--config", config, "--trace", trace],
        );
    }

    fn roles(&self, fixture: &Fixture) -> Running {
        roles_in(&files(fixture.root.path()), &self.root).unwrap()
    }
}

fn installed() -> (Fixture, Proc) {
    let mut fixture = Fixture::new(true);
    assert_eq!(fixture.call(false), Ok("installed"));
    let proc = Proc::new(&fixture);
    proc.core(CORE);
    (fixture, proc)
}

fn running(verified_device: bool) -> Running {
    Running {
        core: Some((Slot::Current, true)),
        device: true,
        verified_device,
    }
}

#[test]
fn t3_a2_device_role_counts_its_group_leader_and_adopted_helper() {
    let (fixture, proc) = installed();
    proc.device(LEADER, SUPERVISOR, LEADER);
    assert_eq!(proc.roles(&fixture), running(true));

    // hassmic's helper, adopted by the subreaper supervisor, as on the bench.
    proc.device(3399, SUPERVISOR, LEADER);
    assert_eq!(proc.roles(&fixture), running(true));

    // A helper still parented by the leader is the same role.
    proc.device(3400, LEADER, LEADER);
    assert_eq!(proc.roles(&fixture), running(true));
}

#[test]
fn t3_a2_device_role_refuses_a_second_leader_or_a_stray_group_member() {
    let (fixture, proc) = installed();
    proc.device(LEADER, SUPERVISOR, LEADER);
    proc.device(4000, SUPERVISOR, 4000);
    assert_eq!(proc.roles(&fixture), running(false));

    let (fixture, proc) = installed();
    proc.device(LEADER, SUPERVISOR, LEADER);
    // In the leader's group, but neither its child nor adopted by its supervisor.
    proc.device(3399, 1, LEADER);
    assert_eq!(proc.roles(&fixture), running(false));

    let (fixture, proc) = installed();
    // No leader: the only device process sits in another process's group.
    proc.device(3399, SUPERVISOR, LEADER);
    assert_eq!(proc.roles(&fixture), running(false));
}

#[test]
fn t3_a2_device_role_keeps_the_duplicate_bridge_guard() {
    let (fixture, proc) = installed();
    proc.device(LEADER, SUPERVISOR, LEADER);
    proc.core(4100);
    assert_eq!(
        proc.roles(&fixture),
        Running {
            core: Some((Slot::Current, false)),
            device: true,
            verified_device: true,
        }
    );
}
