//! Echo models nobody has installed on yet (docs/devices.md). Install refuses
//! one unless `--untested-board` opts in, and then tells the device installer,
//! which keeps its own gate.
use crate::{Failure, Result, adb::Adb, cli::UntestedBoard};

/// `ro.product.device`, and the failure that names the model without the opt-in.
const UNTESTED: [(&str, &str); 2] = [
    ("checkers", "untested_board_checkers"),
    ("crown", "untested_board_crown"),
];

/// An unreadable model reads as tested: the device installer refuses an
/// untested one on its own.
const MODEL: &str = "getprop ro.product.device 2>/dev/null || true";

/// Refuses an untested model without the opt-in.
pub(super) async fn gate(adb: &Adb, opted_in: UntestedBoard) -> Result<()> {
    judge(adb.shell(MODEL).await?.trim(), opted_in)
}

fn judge(device: &str, opted_in: UntestedBoard) -> Result<()> {
    match UNTESTED.iter().find(|(model, _)| *model == device) {
        Some(&(_, refusal)) if opted_in == UntestedBoard::Refuse => Err(Failure(refusal)),
        _ => Ok(()),
    }
}

/// The device installer's argument for the opt-in.
pub(super) fn flag(opted_in: UntestedBoard) -> &'static str {
    match opted_in {
        UntestedBoard::Refuse => "",
        UntestedBoard::Allow => " --untested-board",
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Failure,
        UntestedBoard::{Allow, Refuse},
        flag, judge,
    };

    #[test]
    fn untested_models_install_only_with_the_opt_in() {
        for opted_in in [Refuse, Allow] {
            assert_eq!(judge("cronos", opted_in), Ok(()));
            assert_eq!(judge("", opted_in), Ok(()));
        }
        assert_eq!(judge("checkers", Refuse), Err(Failure("untested_board_checkers")));
        assert_eq!(judge("crown", Refuse), Err(Failure("untested_board_crown")));
        assert_eq!(judge("checkers", Allow), Ok(()));
        assert_eq!(judge("crown", Allow), Ok(()));
        assert_eq!((flag(Refuse), flag(Allow)), ("", " --untested-board"));
        for (refusal, model) in [
            ("untested_board_checkers", "Echo Show 5 1st gen"),
            ("untested_board_crown", "Echo Show 8 1st gen"),
        ] {
            let line = crate::cli::output::error_line(refusal);
            assert!(line.contains(model) && line.contains("docs/devices.md") && line.contains("--untested-board"));
        }
    }
}
