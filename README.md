# gdtidy

Formats and lints GDScript, following the [official Godot style guide](https://docs.godotengine.org/en/stable/tutorials/scripting/gdscript/gdscript_styleguide.html). It is one fast binary with no Python, and is meant to replace `gdformat` and `gdlint` in [gdsuite](https://github.com/q-rault/gdsuite).

> **Status:** `gdtidy lint` has gdlint's rules, with the same findings on 14 public projects, plus 9 more ([RFC 0002](rfcs/0002-lint-rules.md)); [the rules page](https://q-rault.github.io/gdsuite/reference/lint-rules) lists them all. `gdtidy fmt` formats to the style guide without ever changing what the code does ([RFC 0003](rfcs/0003-formatter.md)); [the formatting page](https://q-rault.github.io/gdsuite/reference/formatting-style) lists every change it makes.

gdtidy is part of [GDSuite](https://q-rault.github.io/gdsuite/), which runs it as `gdsuite fmt`, `gdsuite lint`, as steps of `gdsuite check`, and from the Godot editor. Its documentation is on GDSuite's site.

## Install

Install [gdsuite](https://q-rault.github.io/gdsuite/install), which includes gdtidy, or:

```sh
cargo install gdtidy
```

## Example

```sh
gdtidy fmt                   # format the whole project in place
gdtidy fmt --check           # change nothing; list the files that would change
gdtidy lint                  # the whole project
gdtidy lint --fix            # repair what is safe to repair, report the rest
gdtidy migrate               # convert gdlintrc and gdformatrc into gdtidy.toml
```

Settings go in `gdtidy.toml` next to `project.godot`, or in the `[lint]` and `[fmt]` sections of `gdsuite.toml`:

```toml
[lint]
disable = ["max-line-length"]

[fmt]
dict-brace-spaces = false       # {"a": 1}
```

## Documentation

- [Formatting](https://q-rault.github.io/gdsuite/check/formatting) and [the formatting style](https://q-rault.github.io/gdsuite/reference/formatting-style): every change `fmt` makes, `# fmt: off`
- [Linting](https://q-rault.github.io/gdsuite/check/linting) and [the lint rules](https://q-rault.github.io/gdsuite/reference/lint-rules): each rule, its fix, silencing comments
- Options for [`fmt`](https://q-rault.github.io/gdsuite/reference/format-options) and [`lint`](https://q-rault.github.io/gdsuite/reference/lint-options), exit codes; settings for [formatting](https://q-rault.github.io/gdsuite/reference/format-settings) and [linting](https://q-rault.github.io/gdsuite/reference/lint-settings)
- [Moving from gdtoolkit](https://q-rault.github.io/gdsuite/existing-project/from-gdtoolkit): `gdtidy migrate`, and the differences with gdlint

The pages' sources are in [`docs/`](docs/): edit them there.

## Scope

Each gdsuite tool answers one question, and a problem belongs to the first tool in this list that can see it:

1. **`gdtidy fmt`**: layout that can be fixed without changing what the code does, and without a judgement call.
2. **gdcompile**: anything Godot's compiler reports, or that needs types, the engine or other files' resources.
3. **gdtest**: anything that needs the code to run.
4. **gdhealth**: anything that needs several files, git history or project-wide figures. gdhealth measures; it does not fail a build on a single function's size.
5. **`gdtidy lint`**: everything else that one file's syntax can answer, such as naming, member order and per-function limits.

So `gdtidy lint` never reports what `gdtidy fmt` would fix, nor what Godot already warns about. Every rule declares the concern it covers (`gdtidy rules --format json`), so gdsuite can check that no two tools claim the same one.

## Crates

| Crate | What it is |
| --- | --- |
| [`gdtidy`](crates/gdtidy) | The command-line tool |
| [`gdsyntax`](https://github.com/q-rault/gdsyntax) | A GDScript parser translated from Godot's own, with a lossless tree, shared with the other gdsuite tools. It has its own repository and is on crates.io. |

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
