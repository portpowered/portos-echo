//! The test host: policy tool, volumes and init services, in memory.
use std::{fs, path::Path};

use echo_boot::Result;

use super::{
    Fake,
    files::{self, Files},
    policy::{self, Tool},
    transaction::{RebootFailure, Service, Step, System, Volume},
};

impl Tool for Fake {
    fn verify_policy_tool(&self, files: &Files<'_>, tool: &Path) -> Result<()> {
        if self.verify_pinned_policy {
            return policy::verify_policy_tool(files, tool);
        }
        if files::read_text(files.trusted_file(tool)?, 100)? != self.policy_bytes {
            return Err("unexpected synthetic policy input");
        }
        Ok(())
    }

    fn policy(&mut self, _tool: &Path, args: &[&Path], print: bool) -> Result<String> {
        assert_eq!(args[0], Path::new("--load"));
        self.calls.push("policy".into());
        if print {
            assert_eq!(args[2], Path::new("--print-rules"));
            if args[1].ends_with("sys/fs/selinux/policy") {
                return Ok(fs::read_to_string(args[1]).unwrap());
            }
            let base =
                "type su { domain }\nallow init su process { transition }\nallow netd su tcp_socket { getopt }\n";
            return Ok(if self.fork || args[1].ends_with("policy.next") {
                format!("{base}type hassmic {{ domain }}\n")
            } else {
                base.to_owned()
            });
        }
        assert_eq!(args[2], Path::new("--apply"));
        assert_eq!(args[4], Path::new("--save"));
        self.rules.push(fs::read_to_string(args[3]).unwrap());
        fs::write(args[5], "compiled policy").unwrap();
        Ok(String::new())
    }

    fn policy_owner(&self) -> policy::Owner {
        self.policy_owner
    }
}

impl System for Fake {
    fn readonly(&mut self, volume: Volume) -> Result<bool> {
        Ok(match volume {
            Volume::System => self.mounts.0,
            Volume::Vendor => self.mounts.1,
        })
    }

    fn remount(&mut self, volume: Volume, readonly: bool) -> Result<()> {
        let (name, current) = match volume {
            Volume::System => ("system", &mut self.mounts.0),
            Volume::Vendor => ("vendor", &mut self.mounts.1),
        };
        *current = readonly;
        self.calls.push(format!("mount {name} {readonly}"));
        Ok(())
    }

    fn service(&mut self, name: &'static str) -> Result<Service> {
        Ok(self.services.get(name).copied().unwrap_or(Service::Absent))
    }

    fn set_service(&mut self, name: &'static str, state: Service) -> Result<()> {
        self.calls.push(format!("service {name} {state:?}"));
        self.services.insert(name, state);
        if self.fail_stop && state == Service::Stopped {
            return Err("seeded stop failure");
        }
        Ok(())
    }

    fn stop_fork_tree(&mut self) -> Result<()> {
        // Runs after init stops the fork, before its data is recorded.
        assert_ne!(self.services["hassmic"], Service::Running);
        self.fork_tree_stops += 1;
        Ok(())
    }

    fn label(&mut self, _new: &Path, _: Option<&Path>) -> Result<()> {
        self.step_and_label_calls += 1;
        if let Some(failure) = self.label_failure {
            return Err(failure);
        }
        Ok(())
    }

    fn reboot(&mut self) -> std::result::Result<(), RebootFailure> {
        if let Some(failure) = self.reboot_failure {
            return Err(failure);
        }
        self.calls.push("reboot".into());
        Ok(())
    }

    fn step(&mut self, step: Step, restoring: bool) -> Result<()> {
        self.step_and_label_calls += 1;
        if restoring {
            self.undo.push(step);
        }
        if self.fail == Some(step) && !restoring {
            return Err("seeded install failure");
        }
        Ok(())
    }
}
