use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::{
    generator::{
        grammar_utils::{ll1_nonterminals, needs_env_binding},
        id::{BindingIds, EndSlot, NonterminalIds, SlotIds, TerminalIds},
        parse_tree_gen::ParseTreeGen,
        parser_gen::ParserGen,
        scanner_gen::ScannerGen,
        terminal_sets::terminal_sets,
    },
    grammar::{
        def::{Alternative, Grammar},
        first_chars::FirstChars,
        first_follow::FirstFollowSets,
        slot::Slot,
        symbols::Definition,
    },
    ids::{BindingId, NonterminalId, SlotId, TerminalId},
};

/// Rejects a `!>>>` restriction whose layout the generated parser cannot
/// measure.
///
/// The restriction is checked at the end of the layout that follows a symbol,
/// so generating it means finding that end. The parser finds it with a scanner
/// match when the layout is a terminal, and with one deterministic parse when
/// the layout is LL(1). Any other layout can end at several positions, which
/// takes a GLL recognizer the generator does not have.
///
/// The generated parser checks postconditions only on rule references.
/// Restrictions on other symbols do not require a layout probe.
fn check_layout_aware_follow(
    grammar: &Grammar,
    ff: &FirstFollowSets,
    config: GenConfig,
) -> io::Result<()> {
    let uses_probe = grammar.nonterminals().any(|nonterminal| {
        grammar.alternatives(nonterminal).iter().any(|alternative| {
            alternative.symbols.iter().any(|symbol| {
                symbol.as_identifier().is_some()
                    && !symbol.restrictions().layout_aware_follow.is_empty()
            })
        })
    });
    if !uses_probe {
        return Ok(());
    }

    // Layout insertion turns a `!>>>` into a plain `!>>` in a rule without
    // layout, so every restriction reaching this point has a layout to
    // measure.
    let layout = grammar
        .layout_definition()
        .expect("a `!>>>` restriction survives only in a rule with layout");
    // A terminal layout is a scanner match, which always has one end.
    let Definition::Nonterminal(nonterminal) = layout else {
        return Ok(());
    };
    let is_ll1 = ff.is_ll1(nonterminal);
    if config.ll1_optimization && is_ll1 {
        return Ok(());
    }
    let name = &nonterminal.name;
    let message = if is_ll1 {
        format!("`!>>>` requires the `ll1` option when layout `{name}` is an LL(1) syntax rule")
    } else {
        format!("`!>>>` requires layout `{name}` to be a lexical rule or an LL(1) syntax rule")
    };
    Err(io::Error::other(message))
}

fn collect_binding_names(alternative: &Alternative, binding_ids: &mut BindingIds) {
    for (pos, symbol) in alternative.symbols.iter().enumerate() {
        let Some(pattern) = symbol.binding_pattern() else {
            continue;
        };
        for name in pattern.names() {
            if needs_env_binding(alternative, pos, name) {
                binding_ids.insert(name.clone());
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct GenConfig {
    pub ll1_optimization: bool,
    pub match_memo: bool,
    /// When true, scaffold a CLI: Cargo.toml + src/main.rs. When false,
    /// the caller owns Cargo.toml and no CLI binary is emitted.
    pub cli: bool,
    /// When true, emit a wasm bundle: a standalone lib crate plus a
    /// `wasm-bindgen` wrapper crate under `wasm/` and a `manifest.json`. A
    /// wasm bundle has no CLI, so `wasm` and `cli` are mutually exclusive.
    pub wasm: bool,
    /// When true, the generated parser runs in the first-parse mode, as if the
    /// grammar is unambiguous.
    ///
    /// Static ambiguity detection for the full class of context-free grammars is
    /// undecidable. Iguana detects ambiguities at runtime and returns a parse forest
    /// containing all the derivations. The first-parse mode may silently disambiguate,
    /// returning the first parse tree while in reality there were multiple
    /// derivations. The first-parse mode is only recommended if the user understands its
    /// implications, has a well-tested grammar, and wants better performance.
    ///
    /// The first-parse mode changes the parser behavior as follows:
    /// - The parser stops when it finds the first derivation of the start nonterminal
    ///   that spans the whole input, without exploring the pending descriptors.
    /// - The machinery for detecting and recording ambiguity nodes, e.g., SPPF node
    ///   indexes, is disabled.
    ///
    /// The parse tree types are the same in both modes, so switching the mode
    /// only requires regenerating the parser. A parse tree from the first-parse
    /// mode does not contain `Amb` nodes.
    pub first_parse: bool,
    /// When true, the generated parser shares the code that is the same for
    /// different grammar slots: such slots share one arm of its main loop,
    /// which makes the parser smaller and faster to compile. A shared arm
    /// computes the ids of the current and the next slot from the matched slot
    /// id instead of using constants.
    ///
    /// True by default.
    pub merged_slots: bool,
    /// Whether rustfmt formats the generated Rust files.
    ///
    /// True by default.
    pub format: bool,
}

impl Default for GenConfig {
    fn default() -> Self {
        Self {
            ll1_optimization: true,
            match_memo: true,
            cli: true,
            wasm: false,
            first_parse: false,
            merged_slots: true,
            format: true,
        }
    }
}

pub struct GenerateResult {
    /// Wall-clock time for the whole of `generate_sources`, formatting
    /// included.
    pub total_duration_ms: u64,
    /// Time spent formatting the parser sources in `generate_sources`.
    ///
    /// Zero when formatting is disabled or rustfmt is unavailable. Formatting
    /// performed by `generate_scaffold` is not included.
    pub format_duration_ms: u64,
}

mod cargo_toml_gen;
mod format;
pub use cargo_toml_gen::{pinned_cli_runtime_dependency, pinned_runtime_dependency};
pub use format::format_files;
mod gen_config_file;
pub use gen_config_file::GenConfigFile;
mod grammar_gen;
pub(crate) mod grammar_utils;
mod id;
mod lib_gen;
mod literal_set;
mod main_gen;
mod manifest_gen;
mod parse_tree_gen;
mod parser_gen;
mod return_value;
mod scanner_gen;
mod terminal_sets;
mod wasm_gen;

mod post_process;
pub use post_process::post_process;
pub(crate) mod utils;

const GENERATED_HEADER_RUST: &str = "// @generated by iguana. Do not edit manually.\n";

/// The number of values of the id type `T`
fn id_capacity<T>() -> usize {
    // 2 to the power of the size of `T` in bits.
    1 << (8 * size_of::<T>())
}

/// Rejects a grammar that has more nonterminals, terminals, slots, or
/// bindings than their id types have values.
fn check_id_limits(
    nonterminals: usize,
    terminals: usize,
    slots: usize,
    bindings: usize,
) -> io::Result<()> {
    let counts = [
        ("nonterminals", nonterminals, id_capacity::<NonterminalId>()),
        // Epsilon and the end of the input take the two ids after the ids of
        // the terminals.
        ("terminals", terminals, id_capacity::<TerminalId>() - 2),
        ("slots", slots, id_capacity::<SlotId>()),
        ("bindings", bindings, id_capacity::<BindingId>()),
    ];
    for (kind, count, limit) in counts {
        if count > limit {
            return Err(io::Error::other(format!(
                "the grammar has {count} {kind}, and a generated parser supports at most {limit}"
            )));
        }
    }
    Ok(())
}

fn assign_slot_ids<'a>(grammar: &'a Grammar, nonterminal_ids: &mut NonterminalIds) -> SlotIds<'a> {
    let mut slot_ids = SlotIds::default();
    // The nonterminals are iterated in nonterminal-id order, which puts
    // non-parameterized nonterminals first (sorted at construction in
    // `NonterminalIds::new`). Iterating in that order means all slots of
    // non-parameterized nonterminals get lower ids than slots of
    // parameterized ones.
    //
    // The slots of one alternative take consecutive ids in position order. The
    // runtime relies on this to find the slot a call was made from, one id
    // below its return slot (`Grammar::previous_slot`).
    let mut sorted_nonterminals: Vec<_> = grammar.nonterminals().collect();
    sorted_nonterminals.sort_by_key(|nt| nonterminal_ids.get_id(nt).0);
    for nonterminal in sorted_nonterminals {
        let alternatives = grammar.alternatives(nonterminal);
        for (index, alternative) in alternatives.iter().enumerate() {
            for pos in 0..alternative.symbols.len() {
                let slot = Slot::new(nonterminal, alternative, pos);
                slot_ids.insert(slot);
            }
            let last_symbol_index = alternative.symbols.len();
            let end_slot = Slot::new(nonterminal, alternative, last_symbol_index);
            let end_slot_id = slot_ids.insert(end_slot);
            let nonterminal_id = nonterminal_ids.get_id(nonterminal);
            let end_slot = EndSlot {
                index,
                slot_id: end_slot_id,
            };
            nonterminal_ids.add_end_slot(nonterminal_id, end_slot);
        }
    }

    slot_ids
}

/// Generate parser source files into `<output_dir>/src/`.
///
/// Writes lib.rs, grammar.rs, parser.rs, scanner.rs, and parse_tree.rs. Does
/// not touch Cargo.toml or main.rs; those belong to `generate_scaffold`.
///
/// `highlighting_rules` is the file with the language's highlighting rules
/// (`highlighting_rules_path`), if it has one.
pub fn generate_sources(
    grammar: &Grammar,
    output_dir: &Path,
    config: GenConfig,
    highlighting_rules: Option<&Path>,
) -> io::Result<GenerateResult> {
    let start = Instant::now();
    return_value::validate(grammar)?;
    let mut nonterminal_ids = NonterminalIds::new(grammar.nonterminals().cloned());
    let mut terminal_ids = TerminalIds::default();
    for terminal in grammar.terminals() {
        terminal_ids.insert(terminal.clone());
    }
    let mut binding_ids = BindingIds::default();
    for nt in grammar.nonterminals() {
        for param in &nt.parameters {
            binding_ids.insert(param.name.clone());
        }
        for alternative in grammar.alternatives(nt) {
            collect_binding_names(alternative, &mut binding_ids);
        }
    }
    let slot_ids = assign_slot_ids(grammar, &mut nonterminal_ids);
    check_id_limits(
        nonterminal_ids.len(),
        terminal_ids.len(),
        slot_ids.slots().count(),
        binding_ids.names().count(),
    )?;

    let ff = FirstFollowSets::new(grammar);
    // Checked before the first write, so a rejected grammar leaves no
    // half-written sources behind.
    check_layout_aware_follow(grammar, &ff, config)?;
    let cyclic_nonterminals = ff.cyclic_nonterminals();
    if config.first_parse && !cyclic_nonterminals.is_empty() {
        let mut names: Vec<_> = cyclic_nonterminals
            .iter()
            .map(|nt| nt.name.as_str())
            .collect();
        names.sort_unstable();
        return Err(io::Error::other(format!(
            "first-parse mode does not support nonterminals that can derive themselves without consuming input: {} (conditions and restrictions are not taken into account)",
            names.join(", ")
        )));
    }

    if !output_dir.exists() {
        fs::create_dir_all(output_dir)?;
    }
    let src_dir = output_dir.join("src");
    if !src_dir.exists() {
        fs::create_dir(&src_dir)?;
    }

    let lib_path = src_dir.join("lib.rs");
    let parser_path = src_dir.join("parser.rs");
    let scanner_path = src_dir.join("scanner.rs");
    let parse_tree_path = src_dir.join("parse_tree.rs");
    let grammar_path = src_dir.join("grammar.rs");

    write_rust_file(
        post_process(&lib_gen::generate(grammar, &src_dir, highlighting_rules)?.to_string()),
        &lib_path,
    )?;

    let ll1_nonterminals = ll1_nonterminals(grammar, &ff, &config);
    let (terminal_sets, match_any_count) =
        terminal_sets(grammar, &ff, &terminal_ids, &ll1_nonterminals);
    let first_chars = FirstChars::new(grammar);
    let terminal_first_chars = grammar_gen::terminal_first_chars(&terminal_ids, &first_chars);

    let mut parser_gen = ParserGen::new(
        grammar,
        &nonterminal_ids,
        &terminal_ids,
        &slot_ids,
        &binding_ids,
        &ff,
        &ll1_nonterminals,
        config,
    );
    let parser_code = parser_gen.generate();
    write_rust_file(post_process(&parser_code.to_string()), &parser_path)?;

    write_rust_file(
        post_process(
            &ScannerGen::new(
                grammar,
                &terminal_ids,
                &terminal_first_chars,
                &terminal_sets,
                match_any_count,
                config,
            )
            .generate()
            .to_string(),
        ),
        &scanner_path,
    )?;

    let parse_tree_gen = ParseTreeGen::new(
        grammar,
        &nonterminal_ids,
        &terminal_ids,
        cyclic_nonterminals,
    );
    write_rust_file(
        post_process(&parse_tree_gen.generate().to_string()),
        &parse_tree_path,
    )?;

    write_rust_file(
        post_process(
            &grammar_gen::generate(
                grammar,
                &ff,
                &first_chars,
                &nonterminal_ids,
                &terminal_ids,
                &slot_ids,
                &terminal_sets,
                &terminal_first_chars,
                &ll1_nonterminals,
            )
            .to_string(),
        ),
        &grammar_path,
    )?;

    let generated = [
        lib_path.as_path(),
        parser_path.as_path(),
        scanner_path.as_path(),
        parse_tree_path.as_path(),
        grammar_path.as_path(),
    ];
    let format_duration = if config.format {
        format_files(&generated)?
    } else {
        Duration::ZERO
    };

    Ok(GenerateResult {
        total_duration_ms: start.elapsed().as_millis() as u64,
        format_duration_ms: format_duration.as_millis() as u64,
    })
}

/// Scaffold Cargo.toml and, for a CLI parser, src/main.rs into `output_dir`.
///
/// The Cargo.toml shape follows `config`: a wasm lib crate, a standalone CLI
/// parser crate, or a minimal workspace-member lib. `src/main.rs` is written
/// only for the CLI shape (`config.cli` and not `config.wasm`); a wasm bundle
/// and a workspace-member lib have no binary.
///
/// `src/main.rs` is generated output and is rewritten on every run, like the
/// lib sources. Cargo.toml is configuration the user owns (dependencies,
/// license, versions), so an existing one is preserved; `force` overwrites it
/// (useful when the Cargo.toml template has changed and you want the new
/// shape). The generator does not create or modify license or notice files;
/// those belong to the generated project.
pub fn generate_scaffold(
    grammar: &Grammar,
    output_dir: &Path,
    config: GenConfig,
    runtime_path: Option<&Path>,
    bin_name: Option<&str>,
    force: bool,
) -> io::Result<()> {
    if !output_dir.exists() {
        fs::create_dir_all(output_dir)?;
    }
    let src_dir = output_dir.join("src");
    if !src_dir.exists() {
        fs::create_dir(&src_dir)?;
    }

    let cargo_toml = output_dir.join("Cargo.toml");
    if force || !cargo_toml.exists() {
        write_plain_file(
            cargo_toml_gen::generate(grammar, config, runtime_path, bin_name),
            &cargo_toml,
        )?;
    }

    if config.cli && !config.wasm {
        let main_code = main_gen::generate(grammar);
        let main_path = src_dir.join("main.rs");
        write_rust_file(post_process(&main_code.to_string()), &main_path)?;
        // Only the main.rs this branch writes is formatted.
        if config.format {
            format_files(&[&main_path])?;
        }
    }

    Ok(())
}

/// Write the wasm wrapper crate under `output_dir/wasm/` and the bundle's
/// `manifest.json`. The parser lib sources and the root crate's Cargo.toml come
/// from `generate_sources` and `generate_scaffold`.
///
/// The wrapper `lib.rs` and `manifest.json` are derived from the grammar and
/// always overwritten. The wrapper `Cargo.toml` is scaffolding, so it is
/// written only when absent (or when `force` is set), preserving a hand-edited
/// dependency such as a local path to the runtime.
///
/// `highlighting` is whether the language has highlighting rules.
pub fn generate_wasm(
    grammar: &Grammar,
    output_dir: &Path,
    config: GenConfig,
    highlighting: bool,
    runtime_path: Option<&Path>,
    force: bool,
) -> io::Result<()> {
    let wasm_dir = output_dir.join("wasm");
    let wasm_src = wasm_dir.join("src");
    if !wasm_src.exists() {
        fs::create_dir_all(&wasm_src)?;
    }

    write_rust_file(
        post_process(&wasm_gen::generate(grammar, highlighting, config.match_memo).to_string()),
        &wasm_src.join("lib.rs"),
    )?;

    let wasm_cargo = wasm_dir.join("Cargo.toml");
    if force || !wasm_cargo.exists() {
        write_plain_file(
            cargo_toml_gen::generate_wasm_wrapper(grammar, runtime_path),
            &wasm_cargo,
        )?;
    }

    write_plain_file(
        manifest_gen::generate(grammar),
        &output_dir.join("manifest.json"),
    )?;

    if config.format {
        format_files(&[&wasm_src.join("lib.rs")])?;
    }

    Ok(())
}

fn write_rust_file(content: impl AsRef<str>, path: &Path) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(GENERATED_HEADER_RUST.as_bytes())?;
    file.write_all(b"\n")?;
    file.write_all(content.as_ref().as_bytes())?;
    file.write_all(b"\n")?;
    Ok(())
}

fn write_plain_file(content: impl AsRef<str>, path: &Path) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(content.as_ref().as_bytes())?;
    file.write_all(b"\n")?;
    Ok(())
}

/// The file with a language's highlighting rules, `src/highlighting.rs` in
/// the grammar file's directory, or `None` if there is no such file. The
/// WebAssembly wrapper calls its functions `rules` and `token_rules`
/// (`iguana_runtime::highlight`).
pub fn highlighting_rules_path(grammar_path: &Path) -> Option<PathBuf> {
    let path = grammar_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("src/highlighting.rs");
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iggy::parse_grammar;
    use std::{
        env, process,
        time::{SystemTime, UNIX_EPOCH},
    };

    /// A new directory for a test in the system's temporary directory.
    fn test_dir(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        env::temp_dir().join(format!("iguana-{name}-{}-{nonce}", process::id()))
    }

    /// The ids of nonterminals, terminals, and slots hold a `u16`, and a
    /// binding id holds a `u8`. Epsilon and the end of the input take two of
    /// the terminal ids.
    #[test]
    fn a_grammar_with_more_items_than_ids_is_rejected() {
        check_id_limits(65_536, 65_534, 65_536, 256).expect("each count is at its limit");

        assert!(check_id_limits(65_537, 0, 0, 0).is_err());
        assert!(check_id_limits(0, 65_535, 0, 0).is_err());
        assert!(check_id_limits(0, 0, 65_537, 0).is_err());

        let error = check_id_limits(0, 0, 0, 257).expect_err("257 bindings are one too many");
        assert_eq!(
            error.to_string(),
            "the grammar has 257 bindings, and a generated parser supports at most 256"
        );
    }

    const HIGHLIGHTING_GRAMMAR: &str = "grammar G\n\nS = \"a\"\n";

    // The grammar's crate declares its own highlighting rules, and another
    // crate generated from the grammar declares them by their path. Once the
    // rules are deleted, neither declares them.
    #[test]
    fn highlighting_rules_are_declared_where_they_are() {
        let dir = test_dir("highlighting");
        // A space, so the path in the declaration has to be one string.
        let grammar_dir = dir.join("a grammar");
        fs::create_dir_all(grammar_dir.join("src")).unwrap();
        let grammar_path = grammar_dir.join("g.iggy");
        fs::write(&grammar_path, HIGHLIGHTING_GRAMMAR).unwrap();
        let grammar: Grammar = parse_grammar(HIGHLIGHTING_GRAMMAR)
            .unwrap()
            .try_into()
            .unwrap();
        let config = GenConfig::default();
        assert_eq!(highlighting_rules_path(&grammar_path), None);

        let source = "pub fn rules() {}\n";
        fs::write(grammar_dir.join("src/highlighting.rs"), source).unwrap();
        let rules = highlighting_rules_path(&grammar_path).unwrap();
        let lib = |crate_dir: &Path| fs::read_to_string(crate_dir.join("src/lib.rs")).unwrap();

        generate_sources(&grammar, &grammar_dir, config, Some(&rules)).unwrap();
        assert!(lib(&grammar_dir).contains("pub mod highlighting;"));
        assert!(!lib(&grammar_dir).contains("#[path"));

        let other_dir = dir.join("other");
        generate_sources(&grammar, &other_dir, config, Some(&rules)).unwrap();
        let path = fs::canonicalize(&rules).unwrap();
        let declaration = format!("#[path = {:?}]", path.to_str().unwrap());
        assert!(
            lib(&other_dir).contains(&declaration),
            "{}",
            lib(&other_dir)
        );

        // A copy from an earlier version of Iguana does not count as rules.
        fs::remove_file(&rules).unwrap();
        fs::write(other_dir.join("src/highlighting.rs"), source).unwrap();
        assert_eq!(highlighting_rules_path(&grammar_path), None);
        generate_sources(&grammar, &other_dir, config, None).unwrap();
        assert!(!lib(&other_dir).contains("highlighting"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_wasm_wrapper_highlights_with_the_rules_only_when_there_are_rules() {
        let dir = test_dir("highlighting-wasm");
        let grammar: Grammar = parse_grammar(HIGHLIGHTING_GRAMMAR)
            .unwrap()
            .try_into()
            .unwrap();
        let wrapper = |highlighting| {
            generate_wasm(
                &grammar,
                &dir,
                GenConfig::default(),
                highlighting,
                None,
                true,
            )
            .unwrap();
            fs::read_to_string(dir.join("wasm/src/lib.rs")).unwrap()
        };
        assert!(wrapper(true).contains("highlighting::rules"));
        assert!(!wrapper(false).contains("highlighting::"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn slot_ids_are_consecutive_within_each_alternative() {
        for source in [
            include_str!("../../../iggy/iggy.iggy"),
            include_str!("../../../tests/pepm16_expressions/pepm16_expressions.iggy"),
        ] {
            let grammar: Grammar = parse_grammar(source).unwrap().try_into().unwrap();
            let mut nonterminal_ids = NonterminalIds::new(grammar.nonterminals().cloned());
            let slot_ids = assign_slot_ids(&grammar, &mut nonterminal_ids);
            for nt in grammar.nonterminals() {
                for alternative in grammar.alternatives(nt) {
                    for pos in 1..=alternative.symbols.len() {
                        let current = Slot::new(nt, alternative, pos);
                        let previous = Slot::new(nt, alternative, pos - 1);
                        assert_eq!(
                            slot_ids.get_id(&current).0 - 1,
                            slot_ids.get_id(&previous).0,
                            "{}",
                            current.name(),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn first_parse_mode_rejects_cycles_before_writing_sources() {
        let grammar: Grammar = parse_grammar(
            r#"grammar G
C = C | "b"
"#,
        )
        .unwrap()
        .try_into()
        .unwrap();
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "iguana-first-parse-cycles-{}-{nonce}",
            process::id()
        ));
        let result = generate_sources(
            &grammar,
            &dir,
            GenConfig {
                first_parse: true,
                ..GenConfig::default()
            },
            None,
        );
        let error = result.err().expect("cyclic grammars must be rejected");
        assert_eq!(
            error.to_string(),
            "first-parse mode does not support nonterminals that can derive themselves without consuming input: C (conditions and restrictions are not taken into account)"
        );
        assert!(!dir.exists(), "rejection must precede any generated files");
    }

    // The same structural rule describes an enum variant and its construction:
    //
    //   E = "a" #Lit
    //     > left E "+" E #Add
    //   S = items:E+ E !Add #Root
    //
    // Calls inside the repetition and start-rule origins also lose their
    // precedence arguments. Labels and layout remain part of the structure.
    #[test]
    fn parse_tree_comments_are_structural_in_types_and_builders() {
        let grammar: Grammar = parse_grammar(
            r#"grammar Comments
E = "a" #Lit
  > left E "+" E #Add
S = items:E+ E !Add #Root
@Layout @Regex
WS = [\ ]*
"#,
        )
        .unwrap()
        .try_into()
        .unwrap();
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "iguana-structural-comments-{}-{nonce}",
            process::id()
        ));
        for first_parse in [false, true] {
            generate_sources(
                &grammar,
                &dir,
                GenConfig {
                    first_parse,
                    ..GenConfig::default()
                },
                None,
            )
            .unwrap();
            let source = fs::read_to_string(dir.join("src/parse_tree.rs")).unwrap();
            let comments: Vec<_> = source
                .lines()
                .filter_map(|line| line.trim().strip_prefix("// "))
                .collect();
            for rule in ["E = E WS \"+\" WS E #Add", "S = items:E+ WS E #Root"] {
                assert_eq!(
                    comments.iter().filter(|&&comment| comment == rule).count(),
                    2,
                    "{rule}"
                );
            }
            assert!(comments.contains(&"E+"));
            for comment in &comments {
                for detail in [
                    "E(", " return ", "l_pr", "l_label", "!Add", " & ", ">=", "SlotId",
                ] {
                    assert!(
                        !comment.contains(detail),
                        "desugaring detail in comment: {comment}"
                    );
                }
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    // Switching between the default and the first-parse mode only regenerates
    // the parser: code written against the parse tree types compiles in both.
    // Every source file except parser.rs is the same in both modes.
    #[test]
    fn parse_tree_is_the_same_in_both_modes() {
        let grammar: Grammar = parse_grammar(
            r#"grammar Modes
S = Mod Empty Id+ Id? Id* ("," Id)*
Mod = "public" #Public | "static" #Static
Empty = ()
@Regex
Id = [a-z]+
@Layout @Regex
WS = [\ ]*
"#,
        )
        .unwrap()
        .try_into()
        .unwrap();
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("iguana-modes-{}-{nonce}", process::id()));
        let files = [
            "grammar.rs",
            "lib.rs",
            "parse_tree.rs",
            "parser.rs",
            "scanner.rs",
        ];
        let sources: Vec<Vec<String>> = [false, true]
            .into_iter()
            .map(|first_parse| {
                generate_sources(
                    &grammar,
                    &dir,
                    GenConfig {
                        first_parse,
                        ..GenConfig::default()
                    },
                    None,
                )
                .unwrap();
                files
                    .iter()
                    .map(|file| fs::read_to_string(dir.join("src").join(file)).unwrap())
                    .collect()
            })
            .collect();
        for (i, file) in files.iter().enumerate() {
            if *file == "parser.rs" {
                assert_ne!(sources[0][i], sources[1][i], "{file} must differ");
            } else {
                assert_eq!(sources[0][i], sources[1][i], "{file} must be the same");
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn force_preserves_project_license_and_notice_files() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after the Unix epoch")
            .as_nanos();
        let dir = env::temp_dir().join(format!("iguana-project-license-{}-{nonce}", process::id()));
        fs::create_dir(&dir).expect("temporary directory should be created");
        let project_license = dir.join("LICENSE-MIT");
        let project_notice = dir.join("NOTICE");

        fs::write(&project_license, "Copyright Acme Corp")
            .expect("project license should be written");
        fs::write(&project_notice, "Acme Parser").expect("project notice should be written");

        let grammar: Grammar = parse_grammar("grammar G\n\nS = \"x\"\n")
            .expect("grammar should parse")
            .try_into()
            .expect("grammar should build");
        generate_scaffold(&grammar, &dir, GenConfig::default(), None, None, true)
            .expect("forced scaffolding should succeed");

        assert_eq!(
            fs::read_to_string(&project_license).expect("project license should be readable"),
            "Copyright Acme Corp"
        );
        assert_eq!(
            fs::read_to_string(&project_notice).expect("project notice should be readable"),
            "Acme Parser"
        );
        fs::remove_dir_all(dir).expect("temporary directory should be removed");
    }

    fn grammar_with_layout(layout_body: &str) -> Grammar {
        let source = format!(
            r#"grammar G

S = Id !>>> Semi

@Regex
Id = [a-z]+

@Regex
Semi = ";"

@Layout
Layout = {layout_body}

@Regex
WS = [\ ]+
"#
        );
        parse_grammar(&source)
            .expect("the grammar should be valid")
            .try_into()
            .expect("the grammar should build")
    }

    #[test]
    fn rejects_layout_aware_follow_with_a_non_ll1_layout() {
        let grammar = grammar_with_layout("WS | WS WS");
        let ff = FirstFollowSets::new(&grammar);
        let error = check_layout_aware_follow(&grammar, &ff, GenConfig::default())
            .expect_err("the layout is not LL(1)");

        assert_eq!(
            error.to_string(),
            "`!>>>` requires layout `Layout` to be a lexical rule or an LL(1) syntax rule"
        );
    }

    #[test]
    fn rejects_layout_aware_follow_when_ll1_generation_is_disabled() {
        let grammar = grammar_with_layout("WS*");
        let ff = FirstFollowSets::new(&grammar);
        let config = GenConfig {
            ll1_optimization: false,
            ..GenConfig::default()
        };
        let error = check_layout_aware_follow(&grammar, &ff, config)
            .expect_err("LL(1) generation is disabled");

        assert_eq!(
            error.to_string(),
            "`!>>>` requires the `ll1` option when layout `Layout` is an LL(1) syntax rule"
        );
    }
}
