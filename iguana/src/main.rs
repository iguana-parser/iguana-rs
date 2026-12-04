use std::{
    io,
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Parser, Subcommand};
use iguana_compiler::{
    format::{DEFAULT_LINE_WIDTH, FormatError, format_source},
    generator::{
        GenConfig, GenConfigFile, generate_scaffold, generate_sources, generate_wasm,
        highlighting_rules_path,
    },
    grammar::def::{Grammar, Phase},
    iggy::parse_grammar,
    input::read_to_string,
    utils::{to_pascal_case, to_snake_case},
    validation::{GrammarError, crate_name_error, render_errors},
};

mod viewer;

#[derive(Parser)]
#[command(name = "iguana", version, about = "A practical GLL parser generator")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Create a new iggy grammar project
    ///
    /// Creates the directory and writes a starter .iggy grammar and a .gitignore
    New {
        /// Path of the new project directory
        ///
        /// Must not already exist. The grammar name is the PascalCase form of
        /// the directory name, which starts with an ASCII letter and contains
        /// only ASCII letters, digits, `_`, and `-`.
        path: PathBuf,
    },
    /// Generate a parser crate from an iggy grammar
    ///
    /// Generation knobs (ll1, match_memo, format, first_parse, merged_slots,
    /// bin_name, runtime_path) can be persisted in a gen.toml beside the grammar.
    /// Precedence is the built-in default, then gen.toml, then an explicit
    /// flag.
    Generate {
        /// Path to an iggy grammar file
        ///
        /// Defaults to the .iggy file in the output directory
        #[arg(short, long)]
        grammar: Option<PathBuf>,

        /// Output directory for generated parser (defaults to current directory)
        #[arg(short, long, default_value = ".")]
        output: PathBuf,

        /// Output timing information as JSON (for tool integration)
        #[arg(long)]
        json: bool,

        /// Enable LL(1) optimization in code generation
        ///
        /// True by default.
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        ll1: Option<bool>,

        /// Memoize scanner results (match_token and match_any) during parsing
        ///
        /// True by default.
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        match_memo: Option<bool>,

        /// Format the generated sources with rustfmt
        ///
        /// True by default. If rustfmt is unavailable, Iguana warns and leaves
        /// the sources unformatted. Tools that regenerate on every edit can
        /// pass false.
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        format: Option<bool>,

        /// When true, the generated parser runs in the first-parse mode: it assumes the
        /// grammar is unambiguous and stops at the first derivation that spans the input.
        /// The parse tree types are the same in both modes.
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        first_parse: Option<bool>,

        /// Share the code that is the same for different grammar slots
        ///
        /// True by default.
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        merged_slots: Option<bool>,

        /// Scaffold a CLI binary (Cargo.toml + src/main.rs)
        ///
        /// When false, the caller owns Cargo.toml and no CLI binary is emitted
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        cli: bool,

        /// Emit a wasm bundle into webview/
        ///
        /// A lib crate, a wasm-bindgen wrapper crate under wasm/, a
        /// manifest.json, and the web viewer. Serve it with iguana try. The
        /// bundle has no CLI and a fixed location, so --wasm conflicts with
        /// --cli and -o
        #[arg(long, conflicts_with_all = ["cli", "output"])]
        wasm: bool,

        /// Point the generated crate's iguana-runtime dependency at a local path
        ///
        /// Replaces the default crates.io dependency. Applies to the standalone
        /// (--cli) and wasm shapes; use it to develop the runtime alongside a
        /// grammar or pin the bundle to a specific local checkout
        #[arg(long)]
        runtime_path: Option<PathBuf>,

        /// Name the parser binary
        ///
        /// Defaults to the crate name (the grammar name in snake_case). Use it
        /// when that name would clash with an existing command, like a Java
        /// grammar whose binary would otherwise be "java"
        #[arg(long, value_name = "NAME", conflicts_with = "wasm")]
        bin_name: Option<String>,

        /// Overwrite an existing Cargo.toml with the scaffold template
        ///
        /// Without it, an existing Cargo.toml is preserved so local edits
        /// (dependencies, license, versions) survive regeneration
        #[arg(long)]
        force: bool,

        /// Print the grammar after the given pipeline phases (comma-separated) to stderr
        ///
        /// Keeps generating afterward. Pass the flag with no value to list the
        /// available phases
        #[arg(long, value_delimiter = ',', num_args = 0..)]
        print_phase: Option<Vec<String>>,
    },
    /// Format iggy grammar files in place
    ///
    /// Leaves a file as it is when its grammar does not parse, or when a
    /// comment is in a position the formatter does not support
    Fmt {
        /// Paths to iggy grammar files
        #[arg(required = true, value_name = "GRAMMAR")]
        grammars: Vec<PathBuf>,

        /// Do not write any file, and fail when a file is not formatted
        #[arg(long)]
        check: bool,

        /// Maximum width of a line
        ///
        /// A rule body wraps 24 characters before it, which leaves room for
        /// the labels. A line with a comment or a single long symbol can be
        /// longer than the width
        #[arg(long, value_name = "WIDTH", default_value_t = DEFAULT_LINE_WIDTH)]
        line_width: usize,
    },
    /// Serve the wasm bundle in webview/ over HTTP
    ///
    /// Build the bundle first with iguana generate --wasm
    Try {
        /// Port to listen on
        #[arg(short, long, default_value_t = 8000)]
        port: u16,
    },
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::New { path } => new_project(&path)?,
        Commands::Generate {
            grammar,
            output,
            json,
            ll1,
            match_memo,
            format,
            first_parse,
            merged_slots,
            cli,
            wasm,
            runtime_path,
            bin_name,
            force,
            print_phase,
        } => {
            let dump_phases = match print_phase {
                None => Vec::new(),
                Some(tokens) if tokens.is_empty() => {
                    print!("{}", available_phases());
                    return Ok(());
                }
                Some(tokens) => match resolve_phases(&tokens) {
                    Ok(phases) => phases,
                    Err(token) => {
                        eprintln!("error: unknown phase `{token}`\n\n{}", available_phases());
                        std::process::exit(2);
                    }
                },
            };
            let resolved_path;
            let path = match grammar.as_deref() {
                Some(path) => path,
                None => {
                    resolved_path = find_iggy_file(&output)?;
                    &resolved_path
                }
            };
            // A wasm bundle always lands in webview/ (-o conflicts with --wasm);
            // the grammar was already resolved from the output dir above.
            let output = if wasm {
                PathBuf::from(viewer::WEBVIEW_DIR)
            } else {
                output
            };
            let source = read_to_string(path)
                .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
            let grammar_def = parse_grammar(&source)
                .map_err(|errors| io::Error::other(render_errors(&errors, path, &source)))?;
            // Layer the config: built-in defaults, then a gen.toml beside the
            // grammar, then the explicit CLI flags. A flag left unset (None)
            // falls through to the file, and a key absent from the file falls
            // through to the default.
            let file = GenConfigFile::load(path)?;
            let mut config = GenConfig {
                // A wasm bundle has no CLI, so --wasm forces the lib-only shape.
                cli: cli && !wasm,
                wasm,
                ..GenConfig::default()
            };
            config.apply_file(&file);
            if let Some(ll1) = ll1 {
                config.ll1_optimization = ll1;
            }
            if let Some(match_memo) = match_memo {
                config.match_memo = match_memo;
            }
            if let Some(format) = format {
                config.format = format;
            }
            if let Some(first_parse) = first_parse {
                config.first_parse = first_parse;
            }
            if let Some(merged_slots) = merged_slots {
                config.merged_slots = merged_slots;
            }
            let bin_name = bin_name.or(file.bin_name);
            let runtime_path = runtime_path.or(file.runtime_path);
            let grammar: Grammar = grammar_def
                .to_grammar(&dump_phases)
                .map_err(|errors: Vec<String>| std::io::Error::other(errors.join("\n")))?;
            // Absolute so the dependency resolves from both webview/ and
            // webview/wasm/; canonicalize also validates the path exists.
            let runtime_path = runtime_path.map(std::fs::canonicalize).transpose()?;
            // A binary name (from --bin-name or gen.toml) only takes effect when
            // the Cargo.toml is scaffolded, so flag the no-op when an existing one
            // is being preserved.
            if bin_name.is_some() && !force && output.join("Cargo.toml").exists() {
                eprintln!(
                    "Warning: the binary name is ignored because {} already has a Cargo.toml; pass --force or set [[bin]] there manually.",
                    output.display()
                );
            }
            let rules = highlighting_rules_path(path);
            // Sources are generated first so a rejected grammar leaves no scaffold behind.
            let result = generate_sources(&grammar, &output, config, rules.as_deref())?;
            generate_scaffold(
                &grammar,
                &output,
                config,
                runtime_path.as_deref(),
                bin_name.as_deref(),
                force,
            )?;
            if config.wasm {
                generate_wasm(
                    &grammar,
                    &output,
                    config,
                    rules.is_some(),
                    runtime_path.as_deref(),
                    force,
                )?;
                iguana_compiler::wasm_build::build(&output.join("wasm"))?;
                viewer::write_assets(&output)?;
            }
            if json {
                println!(
                    "{{\"total_duration_ms\":{},\"format_duration_ms\":{}}}",
                    result.total_duration_ms, result.format_duration_ms
                );
            } else if result.format_duration_ms > 0 {
                println!(
                    "Generated {} grammar in {} ms ({} ms rustfmt)",
                    grammar.name, result.total_duration_ms, result.format_duration_ms
                );
            } else {
                println!(
                    "Generated {} grammar in {} ms",
                    grammar.name, result.total_duration_ms
                );
            }
        }
        Commands::Fmt {
            grammars,
            check,
            line_width,
        } => format_grammars(&grammars, line_width, check)?,
        Commands::Try { port } => viewer::try_bundle(Path::new(viewer::WEBVIEW_DIR), port)?,
    }
    Ok(())
}

/// Formats each grammar file of `paths` for lines of `line_width` characters
/// and writes the formatted text to the file. With `check`, no file is written,
/// and a file whose text would change is reported.
///
/// A grammar that cannot be formatted is reported, and the other files are
/// still formatted. The result is an error when a grammar cannot be formatted,
/// or, with `check`, when a file is not formatted.
fn format_grammars(paths: &[PathBuf], line_width: usize, check: bool) -> io::Result<()> {
    let mut unformatted = 0;
    let mut errors = 0;
    for path in paths {
        match format_grammar(path, line_width) {
            Ok(None) => {}
            Ok(Some(_)) if check => {
                eprintln!("{} is not formatted", path.display());
                unformatted += 1;
            }
            Ok(Some(formatted)) => {
                std::fs::write(path, formatted)?;
                println!("Formatted {}", path.display());
            }
            Err(error) => {
                eprintln!("{error}");
                errors += 1;
            }
        }
    }
    let count = |n: usize| format!("{n} grammar file{}", if n == 1 { "" } else { "s" });
    let mut summary = Vec::new();
    if errors > 0 {
        summary.push(format!("{} could not be formatted", count(errors)));
    }
    if unformatted > 0 {
        summary.push(format!(
            "{} not formatted, run `iguana fmt`",
            count(unformatted)
        ));
    }
    if summary.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(summary.join("\n")))
    }
}

/// The formatted text of the grammar file at `path`, for lines of `line_width`
/// characters, or `None` when the file is formatted already. The result is an
/// error when the file cannot be read or the grammar cannot be formatted.
fn format_grammar(path: &Path, line_width: usize) -> io::Result<Option<String>> {
    let source = read_to_string(path)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    let formatted = format_source(&source, line_width).map_err(|error| match error {
        FormatError::Parse(error) => io::Error::other(render_errors(&[error], path, &source)),
        FormatError::Ambiguous => {
            io::Error::other(format!("{}: the grammar is ambiguous", path.display()))
        }
        FormatError::UnsupportedComment(span) => {
            let error = GrammarError {
                message: "the formatter does not support a comment in this position".to_string(),
                span,
            };
            io::Error::other(render_errors(&[error], path, &source))
        }
    })?;
    Ok((formatted != source).then_some(formatted))
}

fn new_project(path: &Path) -> io::Result<()> {
    if path.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("destination `{}` already exists", path.display()),
        ));
    }

    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("could not derive a project name from `{}`", path.display()),
            )
        })?
        .to_owned();
    check_project_name(&name)?;
    let grammar_name = to_pascal_case(&name);

    std::fs::create_dir_all(path)?;

    let grammar_file = path.join(format!("{name}.iggy"));
    std::fs::write(&grammar_file, starter_grammar(&grammar_name))?;

    std::fs::write(path.join(".gitignore"), "/target\n")?;

    println!("Created iggy grammar project at {}", path.display());
    println!("Run `iguana generate` to generate the parser from {name}.iggy");
    Ok(())
}

/// The directories cargo creates under `target/<profile>/`. A binary with one
/// of these names collides with the directory and fails to build.
const CARGO_OUTPUT_DIRECTORIES: &[&str] = &["build", "deps", "examples", "incremental"];

/// Checks that the project name can be the grammar name and name the
/// generated crate and its binary. The grammar name is the PascalCase form of
/// the project name, and Iggy identifiers are ASCII letters, digits, and
/// underscores, so the project name is limited to those characters plus `-`.
fn check_project_name(name: &str) -> io::Result<()> {
    let invalid = |reason: String| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("`{name}` is not a valid project name: {reason}"),
        )
    };
    let mut chars = name.chars();
    let starts_with_letter = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    let rest_is_valid = chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !starts_with_letter || !rest_is_valid {
        return Err(invalid(
            "a project name starts with an ASCII letter and contains only ASCII letters, \
             digits, `_`, and `-`"
                .to_owned(),
        ));
    }
    let grammar_name = to_pascal_case(name);
    if let Some(reason) = crate_name_error(&grammar_name) {
        return Err(invalid(reason));
    }
    // The scaffold names the binary after the crate.
    let binary_name = to_snake_case(&grammar_name);
    if CARGO_OUTPUT_DIRECTORIES.contains(&binary_name.as_str()) {
        return Err(invalid(format!(
            "the generated binary would be named `{binary_name}`, which is a directory in \
             cargo's build output"
        )));
    }
    Ok(())
}

/// The grammar a new project starts from. One rule is enough for the crate to
/// generate, compile, and parse, and a placeholder keeps lexical rules and
/// layout out of a user's first minute. The text is formatted as `iguana fmt`
/// formats a grammar.
fn starter_grammar(grammar_name: &str) -> String {
    format!("grammar {grammar_name}\n\nS\n  = \"hello\"\n")
}

fn find_iggy_file(directory: &Path) -> std::io::Result<PathBuf> {
    let iggy_files: Vec<_> = std::fs::read_dir(directory)?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "iggy"))
        .collect();

    match iggy_files.len() {
        0 => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("No .iggy file found in {}", directory.display()),
        )),
        1 => Ok(iggy_files[0].path()),
        n => Err(io::Error::other(format!(
            "Found {n} .iggy files in {}. Expected exactly one.",
            directory.display()
        ))),
    }
}

/// Resolves the `--print-phase` tokens into pipeline phases. `all` expands to
/// every phase; duplicates collapse and the result is in pipeline order,
/// independent of the order the tokens were given. Returns the first unknown
/// token on failure.
fn resolve_phases(tokens: &[String]) -> Result<Vec<Phase>, &str> {
    let mut requested = Vec::new();
    for token in tokens {
        if token == "all" {
            requested.extend(Phase::ALL);
        } else {
            requested.push(token.parse().map_err(|_| token.as_str())?);
        }
    }
    Ok(Phase::ALL
        .into_iter()
        .filter(|phase| requested.contains(phase))
        .collect())
}

/// A human-readable listing of the `--print-phase` tokens and what each prints.
fn available_phases() -> String {
    use std::fmt::Write;
    let mut message = String::from("Available phases:\n");
    for phase in Phase::ALL {
        writeln!(message, "  {:<15}{}", phase.token(), phase.description()).unwrap();
    }
    writeln!(message, "  {:<15}every phase", "all").unwrap();
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_name_error(name: &str) -> String {
        check_project_name(name).unwrap_err().to_string()
    }

    #[test]
    fn accepted_names_produce_a_starter_grammar_that_parses() {
        for name in [
            "calculator",
            "my-grammar",
            "release_smoke",
            "Foo2",
            "a-b",
            "a-",
            "a--b",
            "a-1",
            "fooBar",
            "grammar",
            "none",
        ] {
            check_project_name(name).unwrap_or_else(|error| panic!("{error}"));
            let source = starter_grammar(&to_pascal_case(name));
            assert!(parse_grammar(&source).is_ok(), "{name}: {source}");
        }
    }

    #[test]
    fn rejects_names_that_do_not_parse_as_a_grammar_name() {
        let rule = "a project name starts with an ASCII letter and contains only ASCII letters, \
                    digits, `_`, and `-`";
        assert_eq!(
            project_name_error("2fast"),
            format!("`2fast` is not a valid project name: {rule}")
        );
        for name in ["foo.bar", "Foo Bar", "foo!", "émile", "_foo", "..."] {
            assert!(project_name_error(name).ends_with(rule), "{name}");
        }
    }

    #[test]
    fn rejects_names_that_cannot_name_the_generated_crate() {
        assert_eq!(
            project_name_error("match"),
            "`match` is not a valid project name: the generated crate would be named `match`, \
             which is a Rust keyword"
        );
        assert_eq!(
            project_name_error("build"),
            "`build` is not a valid project name: the generated binary would be named `build`, \
             which is a directory in cargo's build output"
        );
        assert!(check_project_name("my-match").is_ok());
    }
}
