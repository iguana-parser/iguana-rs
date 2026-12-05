use iguana_compiler::grammar::{
    def::{GrammarDef, SymbolTable},
    symbols::{DefinitionId, Identifier, Symbol},
};
use iguana_compiler::spans::GrammarSpans;
use iguana_runtime::input::Span;
use rustc_hash::{FxHashMap, FxHashSet};

/// The label of an alternative: the `#label` that defines it and the `!label`
/// exclusions that refer to it. An exclusion refers to a label of the rule it
/// is applied to, so `A!x` and `B!x` refer to two labels.
struct Label {
    definition: Span,
    references: Vec<Span>,
}

/// A span per definition, the spans of the references to it, and tables of
/// both sorted for lookup by offset, one for rules and one for labels. A
/// definition is a rule or the label of an alternative.
///
/// `GrammarSpans` answers where a node was written. The name resolution index
/// answers where each resolved name is defined and used.
#[derive(Default)]
pub struct NameResolutionIndex {
    pub definitions: FxHashMap<DefinitionId, Span>,
    pub references: FxHashMap<DefinitionId, Vec<Span>>,
    /// The definitions that are lexical rules. The others are syntax rules.
    lexical_rules: FxHashSet<DefinitionId>,
    /// Every rule head and resolved reference in the source, sorted by span.
    /// The spans do not overlap.
    occurrences: Vec<(Span, DefinitionId)>,
    labels: Vec<Label>,
    /// Every `#label` and resolved `!label` in the source, sorted by span,
    /// with the position of its label in `labels`. The spans do not overlap.
    label_occurrences: Vec<(Span, usize)>,
}

impl NameResolutionIndex {
    pub fn new(grammar_def: &GrammarDef, spans: &GrammarSpans<'_>) -> Self {
        let mut index = Self::default();

        // The head's own id comes from the symbol table rather than from the
        // rule's position, so the order the ids are assigned in stays in the
        // one place that assigns them.
        let symbol_table = grammar_def.symbol_table();
        for rule in &grammar_def.lexical_rules {
            if let Some(id) = symbol_table.get(&rule.head.name) {
                index
                    .definitions
                    .insert(id, spans.terminal(&rule.head).span);
                index.lexical_rules.insert(id);
            }
        }
        for rule in &grammar_def.syntax_rules {
            if let Some(id) = symbol_table.get(&rule.head.name) {
                index
                    .definitions
                    .insert(id, spans.nonterminal(&rule.head).span);
            }
        }

        grammar_def.for_each_identifier(&mut |identifier| index.add_reference(identifier, spans));

        for references in index.references.values_mut() {
            references.sort_by_key(|span| span.left_extent);
        }

        let heads = index
            .definitions
            .iter()
            .map(|(&definition, &span)| (span, definition));
        let references = spans
            .identifiers
            .iter()
            .filter_map(|(identifier, region)| Some((region.span, identifier.definition?)));
        let mut occurrences: Vec<_> = heads.chain(references).collect();
        occurrences.sort_by_key(|(span, _)| span.left_extent);
        debug_assert!(
            occurrences
                .windows(2)
                .all(|pair| pair[0].0.right_extent <= pair[1].0.left_extent),
            "name occurrences overlap",
        );
        index.occurrences = occurrences;
        index.add_labels(grammar_def, &symbol_table, spans);
        index
    }

    /// The span of the definition of the name at `offset` and the spans of
    /// the references to it, in source order. `None` when `offset` is not on a
    /// resolved name.
    pub fn references_at(&self, offset: u32) -> Option<(Option<Span>, &[Span])> {
        if let Some(rule) = occurrence_at(&self.occurrences, offset) {
            let references = self.references.get(&rule).map_or(&[][..], Vec::as_slice);
            return Some((self.definitions.get(&rule).copied(), references));
        }
        let label = &self.labels[occurrence_at(&self.label_occurrences, offset)?];
        Some((Some(label.definition), &label.references))
    }

    /// Whether `offset` is on a `#label` or on a resolved `!label`.
    #[cfg(test)]
    pub fn is_on_label(&self, offset: u32) -> bool {
        occurrence_at(&self.label_occurrences, offset).is_some()
    }

    /// Every rule head and resolved reference, sorted by span, with its
    /// rule's definition.
    pub fn rule_names(&self) -> &[(Span, DefinitionId)] {
        &self.occurrences
    }

    pub fn is_lexical_rule(&self, definition: DefinitionId) -> bool {
        self.lexical_rules.contains(&definition)
    }

    /// Adds the label of each labeled alternative, and each `!label` as a
    /// reference to the label of that name in the rule the exclusion is
    /// applied to. A `!label` without such a label is not a reference.
    fn add_labels(
        &mut self,
        grammar_def: &GrammarDef,
        symbol_table: &SymbolTable,
        spans: &GrammarSpans<'_>,
    ) {
        let mut labels_of_rules: FxHashMap<(DefinitionId, &str), usize> = FxHashMap::default();
        for rule in &grammar_def.syntax_rules {
            let Some(id) = symbol_table.get(&rule.head.name) else {
                continue;
            };
            for alternative in rule.alternatives() {
                let (Some(name), Some(definition)) =
                    (&alternative.label, spans.alternative_label(alternative))
                else {
                    continue;
                };
                labels_of_rules.insert((id, name), self.labels.len());
                self.labels.push(Label {
                    definition,
                    references: vec![],
                });
            }
        }

        grammar_def.for_each_symbol(&mut |symbol| {
            let Symbol::Exclude {
                symbol: target,
                labels,
            } = symbol
            else {
                return;
            };
            let Some(rule) = target.as_identifier().and_then(|id| id.definition) else {
                return;
            };
            for (name, &span) in labels.iter().zip(spans.label_spans(symbol)) {
                if let Some(&label) = labels_of_rules.get(&(rule, name.as_str())) {
                    self.labels[label].references.push(span);
                }
            }
        });

        // The references of a label are in source order, the order in which
        // the symbols are visited.
        let mut occurrences = vec![];
        for (index, label) in self.labels.iter().enumerate() {
            occurrences.push((label.definition, index));
            occurrences.extend(label.references.iter().map(|&span| (span, index)));
        }
        occurrences.sort_by_key(|(span, _)| span.left_extent);
        self.label_occurrences = occurrences;
    }

    fn add_reference(&mut self, identifier: &Identifier, spans: &GrammarSpans<'_>) {
        let Some(definition) = identifier.definition else {
            return;
        };
        self.references
            .entry(definition)
            .or_default()
            .push(spans.identifier(identifier).span);
    }
}

/// The value of the occurrence that contains `offset`. The occurrences are
/// sorted by span and do not overlap.
fn occurrence_at<T: Copy>(occurrences: &[(Span, T)], offset: u32) -> Option<T> {
    let following = occurrences.partition_point(|(span, _)| span.left_extent <= offset);
    let &(span, value) = occurrences[..following].last()?;
    (offset < span.right_extent).then_some(value)
}
