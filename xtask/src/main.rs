// docs/program/rules.md exempts the xtask tool's command-line output.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::process::ExitCode;

mod ci_parity;
mod coverage;
mod lint_deps;
mod lint_rules;
mod lint_shape;
mod test_budget;

#[derive(Debug, PartialEq)]
enum Subcommand {
    Deps,
    Rules,
    Shape,
    Parity,
    Coverage,
    Budget,
}

fn dispatch(subcommand: Option<&str>) -> Result<Subcommand, &'static str> {
    match subcommand {
        Some("lint-deps") => Ok(Subcommand::Deps),
        Some("lint-rules") => Ok(Subcommand::Rules),
        Some("lint-shape") => Ok(Subcommand::Shape),
        Some("ci-parity") => Ok(Subcommand::Parity),
        Some("coverage-check") => Ok(Subcommand::Coverage),
        Some("test-budget") => Ok(Subcommand::Budget),
        _ => Err("Usage: cargo xtask <subcommand>"),
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let subcommand = args.first().map(String::as_str);
    let arity_ok = match subcommand {
        Some("coverage-check") => args.len() == 3,
        // The junit path, nextest's exit status, then the nextest command to re-run a crate over its cap.
        Some("test-budget") => args.len() >= 4,
        _ => args.len() == 1,
    };
    if !arity_ok {
        eprintln!(
            "Usage: cargo xtask <subcommand>; coverage-check <lcov-path> <base-ref>; \
             test-budget <junit-path> <nextest-status> <nextest command...>"
        );
        return ExitCode::from(2);
    }
    let result = match dispatch(subcommand) {
        Ok(Subcommand::Shape) => {
            println!("{}", lint_shape::header());
            let (status, lines) = lint_shape::outcome(lint_shape::run());
            for line in lines {
                println!("{line}");
            }
            return ExitCode::from(status);
        }
        Ok(Subcommand::Deps) => lint_deps::run().map_err(|error| {
            eprintln!("{error}");
            "lint-deps failed"
        }),
        Ok(Subcommand::Rules) => lint_rules::run().map_err(|error| {
            eprintln!("{error}");
            "lint-rules failed"
        }),
        Ok(Subcommand::Parity) => ci_parity::run().map_err(|error| {
            eprintln!("{error}");
            "ci-parity failed"
        }),
        Ok(Subcommand::Coverage) => coverage::run(&args[1], &args[2]).map_err(|error| {
            eprintln!("{error}");
            "coverage-check failed"
        }),
        Ok(Subcommand::Budget) => test_budget::run(&args[1], &args[2], &args[3..]).map_err(|error| {
            eprintln!("{error}");
            "test-budget failed"
        }),
        Err(message) => Err(message),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(if message == "Usage: cargo xtask <subcommand>" {
                2
            } else {
                1
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Subcommand, dispatch};

    #[test]
    fn missing_subcommand_returns_usage() {
        assert_eq!(dispatch(None), Err("Usage: cargo xtask <subcommand>"));
    }

    #[test]
    fn unknown_subcommand_returns_usage() {
        assert_eq!(dispatch(Some("unknown")), Err("Usage: cargo xtask <subcommand>"));
    }

    #[test]
    fn shape_subcommand_is_recognized() {
        assert_eq!(dispatch(Some("lint-shape")), Ok(Subcommand::Shape));
    }

    #[test]
    fn deps_subcommand_is_recognized() {
        assert_eq!(dispatch(Some("lint-deps")), Ok(Subcommand::Deps));
    }

    #[test]
    fn rules_subcommand_selects_rules_instead_of_shape() {
        assert_eq!(dispatch(Some("lint-rules")), Ok(Subcommand::Rules));
    }

    #[test]
    fn budget_subcommand_is_recognized() {
        assert_eq!(dispatch(Some("test-budget")), Ok(Subcommand::Budget));
    }
}
