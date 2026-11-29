//! The docs site must keep up with the code: every option, setting and rule
//! option gdtidy has is named on the page that documents it.

use std::fs;
use std::process::Command;

fn gdtidy(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_gdtidy"))
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap()
}

fn page(name: &str) -> String {
    fs::read_to_string(format!(
        "{}/../../docs/content/docs/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
    .replace("\r\n", "\n")
}

/// The subcommands listed under `Commands:` in a help text.
fn subcommands(help: &str) -> Vec<String> {
    help.lines()
        .skip_while(|line| !line.starts_with("Commands:"))
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .map(str::to_string)
        .collect()
}

/// The long options declared in a help text, without `--help` and `--version`.
fn long_options(help: &str) -> Vec<String> {
    help.lines()
        .map(str::trim_start)
        .filter_map(|line| {
            let line = line.strip_prefix('-').and_then(|rest| {
                if rest.starts_with('-') {
                    Some(line)
                } else {
                    rest.split_once(", ").map(|(_, long)| long)
                }
            })?;
            let name = line.strip_prefix("--")?;
            let name: String = name
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            Some(name)
        })
        .filter(|name| !name.is_empty() && name != "help" && name != "version")
        .collect()
}

#[test]
fn every_option_is_in_the_cli_reference() {
    let docs = page("cli-reference.mdx");
    let mut missing = Vec::new();
    let mut checked = 0;
    for command in subcommands(&gdtidy(&["--help"])) {
        for option in long_options(&gdtidy(&[&command, "--help"])) {
            checked += 1;
            if !docs.contains(&format!("--{option}")) {
                missing.push(format!("gdtidy {command} --{option}"));
            }
        }
    }
    assert!(checked >= 5, "found only {checked} options in the help");
    assert!(
        missing.is_empty(),
        "docs/content/docs/cli-reference.mdx does not mention: {}",
        missing.join(", ")
    );
}

/// Every key the config reader accepts, from the `"key" =>` arms of config.rs.
fn setting_keys() -> Vec<String> {
    let source = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/config.rs")).unwrap();
    source
        .lines()
        .filter_map(|line| {
            let rest = line.trim_start().strip_prefix('"')?;
            let (key, arm) = rest.split_once('"')?;
            arm.trim_start().starts_with("=>").then(|| key.to_string())
        })
        .collect()
}

#[test]
fn every_setting_is_documented() {
    let docs = page("configuration.mdx");
    let keys = setting_keys();
    assert!(keys.len() >= 8, "found only {keys:?} in config.rs");
    for key in keys {
        assert!(
            docs.contains(&format!("{key} ="))
                || docs.contains(&format!("[{key}"))
                || docs.contains(&format!(".{key}.")),
            "docs/content/docs/configuration.mdx does not show the `{key}` setting"
        );
    }
}

#[test]
fn every_rule_option_is_documented() {
    let docs = page("rules.mdx");
    let rules: serde_json::Value =
        serde_json::from_str(&gdtidy(&["rules", "--format", "json"])).unwrap();
    for rule in rules.as_array().unwrap() {
        let id = rule["id"].as_str().unwrap();
        let section = docs
            .split(&format!("\n## {id}\n"))
            .nth(1)
            .and_then(|rest| rest.split("\n## ").next())
            .unwrap_or_else(|| panic!("rules.mdx has no section for {id}"));
        for option in rule["options"].as_array().unwrap() {
            let name = option["name"].as_str().unwrap();
            assert!(
                section.contains(&format!("`{name}`")),
                "the {id} section of rules.mdx does not name its `{name}` option"
            );
        }
    }
}
