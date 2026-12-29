//! Review changes to the command grammar independently of help text and terminal width.
use super::Cli;
use clap::{Command, CommandFactory};
use std::collections::BTreeSet;

fn grammar(cmd: &Command, path: &str, lines: &mut BTreeSet<String>) {
    let aliases: Vec<_> = cmd.get_all_aliases().collect();
    lines.insert(format!("{path} aliases={aliases:?}"));
    for arg in cmd.get_arguments().filter(|a| !a.is_hide_set()) {
        let mut names = Vec::new();
        if let Some(index) = arg.get_index() {
            names.push(format!("#{index}:{}", arg.get_id()));
        }
        names.extend(
            arg.get_long()
                .into_iter()
                .chain(arg.get_all_aliases().unwrap_or_default())
                .map(|name| format!("--{name}")),
        );
        names.extend(
            arg.get_short()
                .into_iter()
                .chain(arg.get_all_short_aliases().unwrap_or_default())
                .map(|name| format!("-{name}")),
        );
        let mut line = format!(
            "{path} {} {:?} {}",
            names.join("|"),
            arg.get_action(),
            arg.get_num_args().expect("command has been built")
        );
        if arg.is_required_set() {
            line.push_str(" required");
        }
        if !arg.get_default_values().is_empty() {
            line.push_str(&format!(" default={:?}", arg.get_default_values()));
        }
        let allowed = arg.get_possible_values();
        if !allowed.is_empty() {
            let values: Vec<_> = allowed.iter().map(|v| v.get_name()).collect();
            line.push_str(&format!(" choices={values:?}"));
        }
        let conflicts: BTreeSet<_> = cmd
            .get_arg_conflicts_with(arg)
            .iter()
            .map(|other| other.get_id())
            .collect();
        if !conflicts.is_empty() {
            line.push_str(&format!(" conflicts={conflicts:?}"));
        }
        assert!(lines.insert(line), "duplicate argument on {path}");
    }
    for child in cmd
        .get_subcommands()
        .filter(|c| !c.is_hide_set() && c.get_name() != "help")
    {
        grammar(child, &format!("{path} {}", child.get_name()), lines);
    }
}

#[test]
fn public_cli_matches_reviewed_options() {
    let mut cli = Cli::command();
    cli.build();
    let mut actual = BTreeSet::new();
    grammar(&cli, "kardyn", &mut actual);
    let expected: BTreeSet<_> = include_str!("../tests/contracts/cli.txt")
        .lines()
        .map(String::from)
        .collect();
    if actual != expected {
        for line in expected.difference(&actual) {
            println!("- {line}");
        }
        for line in actual.difference(&expected) {
            println!("+ {line}");
        }
        panic!("review changes to the public CLI before updating the contract");
    }
}
