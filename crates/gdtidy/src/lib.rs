mod config;
mod discover;
mod fmt;
mod lint;
mod migrate;
mod rules;
mod sarif;
mod suppress;

use std::{fs, path::PathBuf, process::ExitCode};

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use rayon::prelude::*;
use serde::Serialize;

/// Format and lint GDScript, following the official Godot style guide.
#[derive(Parser)]
#[command(name = "gdtidy", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Format GDScript files, following the official style guide
    Fmt(FmtArgs),
    /// Report style and convention problems in GDScript files
    Lint(LintArgs),
    /// List every rule gdtidy can report
    Rules(RulesArgs),
    /// Convert a gdlintrc and a gdformatrc into a gdtidy.toml next to them
    Migrate(MigrateArgs),
}

#[derive(Args)]
struct MigrateArgs {
    /// The gdlintrc and gdformatrc to convert [default: those in this folder,
    /// with or without a leading dot]
    files: Vec<PathBuf>,
    /// Print the configuration instead of writing it
    #[arg(long)]
    stdout: bool,
    /// Replace an existing gdtidy.toml; without it, only the sections it
    /// does not have yet are added. In a gdsuite.toml, existing sections are
    /// never replaced
    #[arg(long)]
    force: bool,
}

#[derive(Args)]
struct FmtArgs {
    /// Files or folders to format; `-` reads standard input and writes
    /// standard output
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Change nothing; list the files that would change
    #[arg(long)]
    check: bool,
    /// Change nothing; print the changes as a unified diff
    #[arg(long)]
    diff: bool,
    #[arg(long, value_enum, default_value_t = RulesFormat::Text)]
    format: RulesFormat,
}

#[derive(Args)]
struct LintArgs {
    /// Files or folders to lint; `-` alone lints standard input
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    #[arg(long, value_enum, default_value_t = LintFormat::Text)]
    format: LintFormat,
    /// Repair the problems that can be repaired safely, then report the rest
    #[arg(long, conflicts_with = "stdin_filename")]
    fix: bool,
    /// With `-`: lint standard input as the file at this path, with its
    /// settings, and show its problems under this path. Editors use it to
    /// lint unsaved text.
    #[arg(long, value_name = "PATH")]
    stdin_filename: Option<PathBuf>,
}

#[derive(Args)]
struct RulesArgs {
    #[arg(long, value_enum, default_value_t = RulesFormat::Text)]
    format: RulesFormat,
}

#[derive(Clone, Copy, ValueEnum)]
enum LintFormat {
    Text,
    Json,
    /// SARIF 2.1.0, for GitHub code scanning
    Sarif,
}

#[derive(Clone, Copy, ValueEnum)]
enum RulesFormat {
    Text,
    Json,
}

/// Exit codes, shared with gdcompile: no problems, problems, could not run.
const OK: u8 = 0;
const PROBLEMS: u8 = 1;
const FAILED: u8 = 2;

/// Runs the command line `args`, whose first item is the program name.
pub fn run<I, T>(args: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let cli = Cli::parse_from(args);
    let result = match cli.command {
        Command::Fmt(args) => fmt(args),
        Command::Lint(args) => run_lint(args),
        Command::Rules(args) => list_rules(args),
        Command::Migrate(args) => run_migrate(args),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("gdtidy: {error:#}");
            ExitCode::from(FAILED)
        }
    }
}

#[derive(Serialize)]
struct FmtReport {
    version: u32,
    files: usize,
    /// Files that were formatted, or with --check or --diff, would be.
    changed: Vec<String>,
    /// For each file in `changed`, where formatting would change it, in order.
    changes: std::collections::BTreeMap<String, Vec<Change>>,
    skipped: Vec<lint::Skipped>,
}

enum Formatted {
    Unchanged,
    Changed { before: String, after: String },
    Skipped(lint::Skipped),
}

fn format_bytes(shown: &str, bytes: &[u8], options: &fmt::Options) -> Formatted {
    match fmt::format(bytes, options) {
        Ok(after) if after.as_bytes() == bytes => Formatted::Unchanged,
        Ok(after) => Formatted::Changed {
            before: String::from_utf8_lossy(bytes).into_owned(),
            after,
        },
        Err(failure) => Formatted::Skipped(match failure {
            fmt::Failure::Syntax {
                line,
                column,
                message,
                not_utf8,
            } => lint::Skipped {
                path: shown.to_string(),
                line,
                column,
                reason: if not_utf8 {
                    lint::SkipReason::NotUtf8
                } else {
                    lint::SkipReason::SyntaxError
                },
                message,
            },
            fmt::Failure::Unsafe => lint::Skipped {
                path: shown.to_string(),
                line: 1,
                column: 1,
                reason: lint::SkipReason::Unsafe,
                message: "formatting would have changed the code, so the file was left as it is; \
                          this is a gdtidy bug, please report it"
                    .to_string(),
            },
        }),
    }
}

fn fmt(args: FmtArgs) -> Result<u8> {
    if args.paths.len() == 1 && args.paths[0].as_os_str() == "-" {
        return fmt_stdin(&args);
    }
    let mut configs = config::Configs::default();
    let mut jobs = Vec::new();
    for target in discover::gdscript_files(&args.paths)? {
        let config = configs.for_file(&target.path)?;
        if !target.explicit && config.fmt_excludes(&std::path::absolute(&target.path)?) {
            continue;
        }
        jobs.push((target.path, config));
    }
    let write = !args.check && !args.diff;
    let outcomes: Vec<(String, Formatted)> = jobs
        .par_iter()
        .map(|(path, config)| {
            let shown = discover::display_path(path);
            let bytes = fs::read(path).with_context(|| format!("cannot read {shown}"))?;
            let outcome = format_bytes(&shown, &bytes, &config.fmt);
            if write && let Formatted::Changed { after, .. } = &outcome {
                fs::write(path, after).with_context(|| format!("cannot write {shown}"))?;
            }
            Ok((shown, outcome))
        })
        .collect::<Result<_>>()?;

    let mut report = FmtReport {
        version: 1,
        files: jobs.len(),
        changed: Vec::new(),
        changes: std::collections::BTreeMap::new(),
        skipped: Vec::new(),
    };
    for (shown, outcome) in &outcomes {
        match outcome {
            Formatted::Unchanged => {}
            Formatted::Changed { before, after } => {
                report.changed.push(shown.clone());
                report.changes.insert(shown.clone(), changes(before, after));
                if args.diff && matches!(args.format, RulesFormat::Text) {
                    print!("{}", unified_diff(shown, before, after));
                }
            }
            Formatted::Skipped(skipped) => report.skipped.push(skipped.clone()),
        }
    }
    match args.format {
        RulesFormat::Json => println!("{}", serde_json::to_string_pretty(&report)?),
        RulesFormat::Text => {
            if args.check {
                for path in &report.changed {
                    println!("{path}");
                }
            }
            for s in &report.skipped {
                eprintln!("{}:{}:{}: skipped: {}", s.path, s.line, s.column, s.message);
            }
            let verb = if write {
                "formatted"
            } else {
                "would be formatted"
            };
            let mut summary = format!(
                "gdtidy: {} file(s) {verb} ({} files",
                report.changed.len(),
                report.files
            );
            if !report.skipped.is_empty() {
                summary += &format!(", {} skipped", report.skipped.len());
            }
            eprintln!("{summary})");
        }
    }
    Ok(if !report.skipped.is_empty() {
        FAILED
    } else if !write && !report.changed.is_empty() {
        PROBLEMS
    } else {
        OK
    })
}

/// `gdtidy fmt -`: for editors. The settings are those of the current folder.
fn fmt_stdin(args: &FmtArgs) -> Result<u8> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::io::stdin().read_to_end(&mut bytes)?;
    let config = config::Configs::default().for_file(std::path::Path::new("stdin.gd"))?;
    match format_bytes("<stdin>", &bytes, &config.fmt) {
        Formatted::Unchanged => {
            if !args.check && !args.diff {
                std::io::Write::write_all(&mut std::io::stdout(), &bytes)?;
            }
            Ok(OK)
        }
        Formatted::Changed { before, after } => {
            if args.diff {
                print!("{}", unified_diff("<stdin>", &before, &after));
            } else if !args.check {
                print!("{after}");
            }
            Ok(if args.check || args.diff {
                PROBLEMS
            } else {
                OK
            })
        }
        Formatted::Skipped(s) => {
            eprintln!("{}:{}:{}: skipped: {}", s.path, s.line, s.column, s.message);
            Ok(FAILED)
        }
    }
}

/// One place formatting would change: lines `first` to `last` (1-based,
/// inclusive) of the file as it is now, and what kind of change it is.
#[derive(Debug, Serialize, PartialEq, Eq)]
struct Change {
    first: usize,
    last: usize,
    kind: ChangeKind,
}

/// What a change does, told apart by comparing the lines before and after.
/// The formatter rewrites the whole file, so this is read from the result,
/// not from which of its steps made the change.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum ChangeKind {
    /// Only whitespace at the end of lines.
    TrailingWhitespace,
    /// Only blank lines added or removed.
    BlankLines,
    /// Only whitespace at the start of lines.
    Indentation,
    /// Only spaces within lines.
    Spacing,
    /// The same code split over more lines, or joined into fewer.
    LineWrapping,
    /// Only `'` turned into `"`, and spacing.
    Quotes,
    /// Anything else, or several of the above at once.
    Other,
}

/// Where `before` differs from `after`. Lines only added are marked on the
/// line they go before, or on the last line at the end of the file.
fn changes(before: &str, after: &str) -> Vec<Change> {
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();
    let line_count = old_lines.len().max(1);
    let mut found: Vec<Change> = Vec::new();
    for op in similar::TextDiff::from_lines(before, after).ops() {
        if matches!(op.tag(), similar::DiffTag::Equal) {
            continue;
        }
        let old = op.old_range();
        let new = op.new_range();
        let kind = change_kind(
            slice(&old_lines, old.clone()),
            slice(&new_lines, new.clone()),
        );
        let first = (old.start + 1).min(line_count);
        let last = old.end.max(first).min(line_count);
        match found.last_mut() {
            Some(previous) if previous.kind == kind && first <= previous.last + 1 => {
                previous.last = previous.last.max(last);
            }
            _ => found.push(Change { first, last, kind }),
        }
    }
    found
}

fn slice<'a>(lines: &'a [&'a str], range: std::ops::Range<usize>) -> &'a [&'a str] {
    &lines[range.start.min(lines.len())..range.end.min(lines.len())]
}

fn change_kind(old: &[&str], new: &[&str]) -> ChangeKind {
    let without_blank = |lines: &[&str]| -> Vec<String> {
        lines
            .iter()
            .filter(|line| !line.trim().is_empty())
            .map(|line| line.to_string())
            .collect()
    };
    let squashed = |lines: &[&str]| -> String {
        lines
            .iter()
            .flat_map(|line| line.chars())
            .filter(|c| !c.is_whitespace())
            .collect()
    };
    if old.len() == new.len() {
        if old
            .iter()
            .zip(new)
            .all(|(o, n)| o.trim_end() == n.trim_end())
        {
            // Equal but for line ends: only trailing whitespace was there.
            return ChangeKind::TrailingWhitespace;
        }
        if old
            .iter()
            .zip(new)
            .all(|(o, n)| o.trim_start() == n.trim_start())
        {
            return ChangeKind::Indentation;
        }
    }
    if without_blank(old) == without_blank(new) {
        return ChangeKind::BlankLines;
    }
    if squashed(old) == squashed(new) {
        return if old.len() == new.len() {
            ChangeKind::Spacing
        } else {
            ChangeKind::LineWrapping
        };
    }
    // Splitting a list over lines adds a trailing comma; joining drops it.
    if old.len() != new.len() && squashed(old).replace(',', "") == squashed(new).replace(',', "") {
        return ChangeKind::LineWrapping;
    }
    if squashed(old).replace('\'', "\"") == squashed(new) {
        return ChangeKind::Quotes;
    }
    ChangeKind::Other
}

#[cfg(test)]
mod change_tests {
    use super::*;

    fn kind(before: &str, after: &str) -> Vec<(usize, usize, ChangeKind)> {
        changes(before, after)
            .into_iter()
            .map(|c| (c.first, c.last, c.kind))
            .collect()
    }

    #[test]
    fn tells_kinds_of_change_apart() {
        use ChangeKind::*;
        assert_eq!(kind("var a=1\n", "var a = 1\n"), [(1, 1, Spacing)]);
        assert_eq!(
            kind("var a = 1   \n", "var a = 1\n"),
            [(1, 1, TrailingWhitespace)]
        );
        assert_eq!(
            kind("if x:\n  pass\n", "if x:\n\tpass\n"),
            [(2, 2, Indentation)]
        );
        assert_eq!(
            kind(
                "var a = 1\nfunc f():\n\tpass\n",
                "var a = 1\n\n\nfunc f():\n\tpass\n"
            ),
            [(2, 2, BlankLines)]
        );
        assert_eq!(kind("var s = 'x'\n", "var s = \"x\"\n"), [(1, 1, Quotes)]);
        assert_eq!(kind("f(a,\n\tb)\n", "f(a, b)\n"), [(1, 2, LineWrapping)]);
        assert_eq!(
            kind("enum E { A, B }\n", "enum E {\n\tA,\n\tB,\n}\n"),
            [(1, 1, LineWrapping)]
        );
        assert_eq!(kind("var a = 1\n", "var b = 2\n"), [(1, 1, Other)]);
    }

    #[test]
    fn keeps_kinds_in_order() {
        use ChangeKind::*;
        assert_eq!(
            kind(
                "var a=1\nvar b = 2\nvar c = 3  \n",
                "var a = 1\nvar b = 2\nvar c = 3\n"
            ),
            [(1, 1, Spacing), (3, 3, TrailingWhitespace)]
        );
    }
}

fn unified_diff(path: &str, before: &str, after: &str) -> String {
    similar::TextDiff::from_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string()
}

#[derive(Serialize)]
struct LintReport {
    version: u32,
    files: usize,
    /// Problems `--fix` repaired; they are not in `diagnostics`.
    fixed: usize,
    diagnostics: Vec<lint::Diagnostic>,
    /// Files that could not be checked, such as files with a syntax error.
    skipped: Vec<lint::Skipped>,
}

/// Problems give 1; a file that could not be checked gives 2 (the check did
/// not fully run), whether or not other files had problems.
fn lint_exit_code(report: &LintReport) -> u8 {
    if !report.skipped.is_empty() {
        FAILED
    } else if !report.diagnostics.is_empty() {
        PROBLEMS
    } else {
        OK
    }
}

fn run_lint(args: LintArgs) -> Result<u8> {
    let stdin = args.paths.len() == 1 && args.paths[0].as_os_str() == "-";
    if args.stdin_filename.is_some() && !stdin {
        anyhow::bail!("--stdin-filename needs `-` as the only path");
    }
    let (files, outcomes) = if stdin {
        (1, vec![(lint_stdin(args.stdin_filename.as_deref())?, 0)])
    } else {
        lint_files(&args)?
    };

    let mut report = LintReport {
        version: 1,
        files,
        fixed: outcomes.iter().map(|(_, fixed)| fixed).sum(),
        diagnostics: Vec::new(),
        skipped: Vec::new(),
    };
    for (outcome, _) in outcomes {
        match outcome {
            lint::Outcome::Checked(diagnostics) => report.diagnostics.extend(diagnostics),
            lint::Outcome::Skipped(skipped) => report.skipped.push(skipped),
        }
    }

    match args.format {
        LintFormat::Json => println!("{}", serde_json::to_string_pretty(&report)?),
        LintFormat::Sarif => println!(
            "{}",
            serde_json::to_string_pretty(&sarif::report(&report.diagnostics, &report.skipped))?
        ),
        LintFormat::Text => {
            for d in &report.diagnostics {
                println!(
                    "{}:{}:{}: {}[{}]: {}",
                    d.path,
                    d.line,
                    d.column,
                    d.severity.as_str(),
                    d.rule,
                    d.message
                );
            }
            for s in &report.skipped {
                eprintln!("{}:{}:{}: skipped: {}", s.path, s.line, s.column, s.message);
            }
            let mut summary = format!(
                "gdtidy: {} problem(s) ({} files",
                report.diagnostics.len(),
                report.files
            );
            if !report.skipped.is_empty() {
                summary += &format!(", {} skipped", report.skipped.len());
            }
            if report.fixed > 0 {
                summary += &format!(", {} fixed", report.fixed);
            }
            eprintln!("{summary})");
        }
    }
    Ok(lint_exit_code(&report))
}

/// Lints the files `args` names: configurations are found first, in order,
/// so errors in them are reported the same way every time; the files are then
/// linted in parallel, and the results keep the files' order. Returns how
/// many files there were, and what each gave with how many problems it fixed.
fn lint_files(args: &LintArgs) -> Result<(usize, Vec<(lint::Outcome, usize)>)> {
    let mut configs = config::Configs::default();
    let mut jobs = Vec::new();
    for target in discover::gdscript_files(&args.paths)? {
        let config = configs.for_file(&target.path)?;
        if !target.explicit && config.excludes(&std::path::absolute(&target.path)?) {
            continue;
        }
        jobs.push((target.path, config));
    }
    let outcomes = jobs
        .par_iter()
        .map(|(path, config)| {
            let shown = discover::display_path(path);
            let mut bytes = fs::read(path).with_context(|| format!("cannot read {shown}"))?;
            let mut fixed = 0;
            if args.fix
                && let Some((text, count)) = lint::fix_file(shown.clone(), &bytes, config)
            {
                fs::write(path, &text).with_context(|| format!("cannot write {shown}"))?;
                bytes = text.into_bytes();
                fixed = count;
            }
            Ok((lint::lint_file(shown, &bytes, config), fixed))
        })
        .collect::<Result<_>>()?;
    Ok((jobs.len(), outcomes))
}

/// `gdtidy lint -`: lints standard input, as the file at `as_file` when given
/// (its settings, and its path in the report), else as a file of the current
/// folder.
fn lint_stdin(as_file: Option<&std::path::Path>) -> Result<lint::Outcome> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::io::stdin().read_to_end(&mut bytes)?;
    let path = as_file.unwrap_or(std::path::Path::new("stdin.gd"));
    let config = config::Configs::default().for_file(path)?;
    let shown = match as_file {
        Some(path) => discover::display_path(path),
        None => "<stdin>".to_string(),
    };
    Ok(lint::lint_file(shown, &bytes, &config))
}

fn list_rules(args: RulesArgs) -> Result<u8> {
    match args.format {
        RulesFormat::Json => println!("{}", serde_json::to_string_pretty(rules::RULES)?),
        RulesFormat::Text => {
            for rule in rules::RULES {
                let state = if rule.default_enabled { "on" } else { "off" };
                println!("{:<28} {:<4} {}", rule.id, state, rule.summary);
            }
        }
    }
    Ok(OK)
}

fn run_migrate(args: MigrateArgs) -> Result<u8> {
    use std::path::Path;
    let is_fmt = |path: &Path| path.to_string_lossy().contains("gdformatrc");
    let find = |names: [&str; 2]| names.into_iter().map(PathBuf::from).find(|p| p.is_file());
    let (lint_source, fmt_source) = if args.files.is_empty() {
        (
            find(["gdlintrc", ".gdlintrc"]),
            find(["gdformatrc", ".gdformatrc"]),
        )
    } else {
        (
            args.files.iter().find(|p| !is_fmt(p)).cloned(),
            args.files.iter().find(|p| is_fmt(p)).cloned(),
        )
    };
    let Some(first) = lint_source.as_ref().or(fmt_source.as_ref()) else {
        anyhow::bail!(
            "no gdlintrc or gdformatrc (with or without a leading dot) in this folder; \
             name the files to convert"
        );
    };
    let folder = first.parent().unwrap_or(std::path::Path::new(""));
    let own_target = folder.join(config::FILE_NAME);
    let suite_target = folder.join(config::SUITE_FILE_NAME);
    // A project with a gdsuite.toml and no gdtidy.toml keeps its settings in
    // gdsuite.toml, so the sections go there.
    let into_suite = !args.stdout && !own_target.exists() && suite_target.is_file();
    let target = if into_suite { suite_target } else { own_target };

    // Without --force, an existing gdtidy.toml keeps its sections and gets
    // the missing ones; gdsuite.toml always keeps them.
    let existing = if target.exists() && (into_suite || (!args.force && !args.stdout)) {
        let text = fs::read_to_string(&target)
            .with_context(|| format!("cannot read {}", target.display()))?;
        let table: toml::Table = text
            .parse()
            .with_context(|| format!("{} is not valid TOML", target.display()))?;
        Some((text, table))
    } else {
        None
    };
    let has = |section: &str| {
        existing
            .as_ref()
            .is_some_and(|(_, table)| table.contains_key(section))
    };

    let mut sections = Vec::new();
    let mut converted = Vec::new();
    for (source, section, convert) in [
        (
            &lint_source,
            "lint",
            migrate::migrate as fn(&str) -> Result<migrate::Migration>,
        ),
        (&fmt_source, "fmt", migrate::migrate_gdformatrc),
    ] {
        let Some(source) = source else { continue };
        if has(section) && into_suite && args.force {
            anyhow::bail!(
                "{} already has [{section}]; remove it to convert {} again",
                target.display(),
                source.display()
            );
        }
        if has(section) {
            eprintln!(
                "gdtidy: {} already has [{section}]; {} is not converted (use --force to replace it)",
                target.display(),
                source.display()
            );
            continue;
        }
        let text = fs::read_to_string(source)
            .with_context(|| format!("cannot read {}", source.display()))?;
        let migration = convert(&text).with_context(|| format!("{}", source.display()))?;
        for note in &migration.notes {
            eprintln!("gdtidy: {note}");
        }
        sections.push(migration.toml);
        // Only the name: the header goes in a committed file, so it must not
        // carry where the project sits on this machine.
        converted.push(source.file_name().map_or_else(
            || source.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        ));
    }
    if sections.is_empty() {
        anyhow::bail!(
            "{} already has every section to convert; use --force to replace it, \
             or --stdout to see the result",
            target.display()
        );
    }
    let toml = match &existing {
        Some((text, _)) if into_suite => format!(
            "{}\n\n# Converted from {} by `gdtidy migrate`.\n{}",
            text.trim_end(),
            converted.join(" and "),
            sections.join("\n")
        ),
        Some((text, _)) => format!("{}\n{}", text.trim_end(), "\n") + &sections.join("\n"),
        None => format!(
            "# Converted from {} by `gdtidy migrate`.\n\n{}",
            converted.join(" and "),
            sections.join("\n")
        ),
    };
    if into_suite {
        config::Config::parse_suite(&toml, None)
    } else {
        config::Config::parse(&toml, None).map(Some)
    }
    .context("the converted configuration is not valid")?;
    if args.stdout {
        print!("{toml}");
        return Ok(OK);
    }
    fs::write(&target, &toml).with_context(|| format!("cannot write {}", target.display()))?;
    eprintln!(
        "gdtidy: wrote {} from {}; the original files are left as they are",
        target.display(),
        converted.join(" and ")
    );
    Ok(OK)
}

/// gdtidy on one script's text, for programs that embed it rather than run
/// it: the gdsuite playground runs it in the browser, as WebAssembly. Paths
/// and files play no part: the settings are a `gdtidy.toml`'s text.
pub mod embed {
    use crate::{config::Config, fmt, lint};

    fn config(settings: &str) -> Result<Config, String> {
        Config::parse(settings, None).map_err(|error| format!("{error:#}"))
    }

    /// The formatted text, or why it was not formatted.
    pub fn format(source: &str, settings: &str) -> Result<String, String> {
        let config = config(settings)?;
        fmt::format(source.as_bytes(), &config.fmt).map_err(|failure| match failure {
            fmt::Failure::Syntax {
                line,
                column,
                message,
                ..
            } => format!("line {line}, column {column}: {message}"),
            fmt::Failure::Unsafe => {
                "the formatted text would not have the same code (a gdtidy bug)".to_string()
            }
        })
    }

    /// The lint problems, as the JSON objects of `gdtidy lint --format json`'s
    /// `diagnostics`, or why the script was not linted (a syntax error).
    pub fn lint_json(source: &str, settings: &str) -> Result<String, String> {
        let config = config(settings)?;
        match lint::lint_file("script.gd".to_string(), source.as_bytes(), &config) {
            lint::Outcome::Checked(diagnostics) => {
                serde_json::to_string(&diagnostics).map_err(|error| error.to_string())
            }
            lint::Outcome::Skipped(skipped) => Err(format!(
                "line {}, column {}: {}",
                skipped.line, skipped.column, skipped.message
            )),
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn formats_and_lints_text() {
            let formatted = super::format("extends Node\nvar x=1\n", "").unwrap();
            assert_eq!(formatted, "extends Node\nvar x = 1\n");
            let problems = super::lint_json("extends Node\n\n\nfunc Foo():\n\tpass\n", "").unwrap();
            assert!(problems.contains("function-name"), "{problems}");
            assert!(
                super::format("func (", "")
                    .unwrap_err()
                    .starts_with("line 1")
            );
            assert!(super::format("", "[nope]").is_err());
        }
    }
}
