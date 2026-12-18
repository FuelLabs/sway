use crate::ops::forc_check;
use clap::Parser;
use forc_pkg::source::IPFSNode;
use forc_util::{forc_result_bail, print_infos, print_on_failure, print_warnings, ForcResult};
use sway_core::{BuildTarget, Engines};

forc_util::cli_examples! {
    crate::cli::Opt {
        [ Check the current project => "forc check" ]
        [ Check the current project with a different path => "forc check --path <PATH>" ]
        [ Check the current project without updating dependencies => "forc check --locked" ]
    }
}

/// Check the current or target project and all of its dependencies for errors.
///
/// This will essentially compile the packages without performing the final step of code generation,
/// which is faster than running forc build.
#[derive(Debug, Default, Parser)]
#[clap(bin_name = "forc check", version, after_help = help())]
pub struct Command {
    /// Build target to use for code generation.
    #[clap(value_enum, default_value_t=BuildTarget::default(), alias="target")]
    pub build_target: BuildTarget,
    /// Path to the project, if not specified, current working directory will be used.
    #[clap(short, long)]
    pub path: Option<String>,
    /// Offline mode, prevents Forc from using the network when managing dependencies.
    /// Meaning it will only try to use previously downloaded dependencies.
    #[clap(long = "offline")]
    pub offline_mode: bool,
    /// Requires that the Forc.lock file is up-to-date. If the lock file is missing, or it
    /// needs to be updated, Forc will exit with an error
    #[clap(long)]
    pub locked: bool,
    /// Terse mode. Limited warning and error output.
    #[clap(long = "terse", short = 't')]
    pub terse_mode: bool,
    /// Disable checking unit tests.
    #[clap(long = "disable-tests")]
    pub disable_tests: bool,
    /// The IPFS Node to use for fetching IPFS sources.
    ///
    /// Possible values: FUEL, PUBLIC, LOCAL, <GATEWAY_URL>
    #[clap(long)]
    pub ipfs_node: Option<IPFSNode>,

    /// Dump all trait implementations for the given type name.
    #[clap(long = "dump-impls", value_name = "TYPE")]
    pub dump_impls: Option<String>,

    #[clap(flatten)]
    pub experimental: sway_features::CliFields,
}

pub(crate) fn exec(command: Command) -> ForcResult<()> {
    let engines = Engines::default();
    let terse = command.terse_mode;
    let mut failed = false;
    for package in forc_check::check_packages(command, &engines)? {
        let (errors, warnings, infos) = package.handler.consume();
        // Type checking can recover from errors and still produce a typed program.
        match package.program {
            Some(program) if errors.is_empty() => {
                print_infos(engines.se(), terse, &infos);
                print_warnings(
                    engines.se(),
                    terse,
                    &package.name,
                    &warnings,
                    &program.kind.tree_type(),
                );
            }
            _ => {
                print_on_failure(engines.se(), terse, &infos, &warnings, &errors, false);
                failed = true;
            }
        }
    }
    if failed {
        forc_result_bail!("unable to type check");
    }
    Ok(())
}
