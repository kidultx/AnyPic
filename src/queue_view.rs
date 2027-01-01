//! Queue visibility and stable-ID selection, independent of application items.

use std::collections::HashSet;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pending,
    Working,
    Done,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Pending,
    Done,
    CompressFailed,
    ExportFailed,
}

impl Filter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Pending,
        Self::Done,
        Self::CompressFailed,
        Self::ExportFailed,
    ];
}

impl fmt::Display for Filter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::All => "全部",
            Self::Pending => "待处理",
            Self::Done => "已完成",
            Self::CompressFailed => "压缩失败",
            Self::ExportFailed => "导出失败",
        })
    }
}

#[derive(Clone, Copy)]
pub struct Facts<'a> {
    pub id: u64,
    pub name: &'a str,
    pub kind: Kind,
    pub export_failed: bool,
}

/// Existing-item counts; eligibility includes selected items hidden by the view.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    pub total: usize,
    pub visible: usize,
    pub selected: usize,
    pub hidden_selected: usize,
    pub compressible: usize,
    pub retryable: usize,
    pub exportable: usize,
}

#[derive(Default)]
pub struct View {
    query: String,
    filter: Filter,
    selected: HashSet<u64>,
}

impl View {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn filter(&self) -> Filter {
        self.filter
    }

    /// Preserve entered text, clearing selection only when that text changes.
    pub fn set_query(&mut self, query: impl Into<String>) -> bool {
        let query = query.into();
        if self.query == query {
            return false;
        }
        self.query = query;
        self.clear_selection();
        true
    }

    pub fn set_filter(&mut self, filter: Filter) -> bool {
        if self.filter == filter {
            return false;
        }
        self.filter = filter;
        self.clear_selection();
        true
    }

    pub fn is_selected(&self, id: u64) -> bool {
        self.selected.contains(&id)
    }

    pub fn set_selected(&mut self, id: u64, selected: bool) {
        if selected {
            self.selected.insert(id);
        } else {
            self.selected.remove(&id);
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    pub fn selected_ids(&self) -> Vec<u64> {
        let mut ids: Vec<_> = self.selected.iter().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// Prune absent IDs without changing selection for any surviving item.
    pub fn retain_ids(&mut self, ids: impl IntoIterator<Item = u64>) {
        let ids: HashSet<_> = ids.into_iter().collect();
        self.selected.retain(|id| ids.contains(id));
    }

    /// Return positions in the original input, never positions in a sorted view.
    pub fn visible_indices<'a>(&self, facts: impl IntoIterator<Item = Facts<'a>>) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        facts
            .into_iter()
            .enumerate()
            .filter_map(|(index, fact)| self.matches(fact, &query).then_some(index))
            .collect()
    }

    pub fn counts<'a>(&self, facts: impl IntoIterator<Item = Facts<'a>>) -> Counts {
        let query = self.query.trim().to_lowercase();
        let mut counts = Counts::default();
        for fact in facts {
            let visible = self.matches(fact, &query);
            counts.total += 1;
            if visible {
                counts.visible += 1;
            }
            if !self.is_selected(fact.id) {
                continue;
            }
            counts.selected += 1;
            if !visible {
                counts.hidden_selected += 1;
            }
            match fact.kind {
                Kind::Pending => counts.compressible += 1,
                Kind::Working => {}
                Kind::Done => counts.exportable += 1,
                Kind::Failed => {
                    counts.compressible += 1;
                    counts.retryable += 1;
                }
            }
        }
        counts
    }

    /// Return (all_checked, indeterminate) for only the supplied visible IDs.
    pub fn visible_selection(&self, ids: impl IntoIterator<Item = u64>) -> (bool, bool) {
        let mut any_selected = false;
        let mut any_unselected = false;
        for id in ids {
            if self.is_selected(id) {
                any_selected = true;
            } else {
                any_unselected = true;
            }
        }
        (
            any_selected && !any_unselected,
            any_selected && any_unselected,
        )
    }

    pub fn set_visible_selected(&mut self, ids: impl IntoIterator<Item = u64>, selected: bool) {
        for id in ids {
            self.set_selected(id, selected);
        }
    }

    fn matches(&self, fact: Facts<'_>, query: &str) -> bool {
        let status_matches = match self.filter {
            Filter::All => true,
            Filter::Pending => fact.kind == Kind::Pending,
            Filter::Done => fact.kind == Kind::Done,
            Filter::CompressFailed => fact.kind == Kind::Failed,
            Filter::ExportFailed => fact.kind == Kind::Done && fact.export_failed,
        };
        status_matches && (query.is_empty() || fact.name.to_lowercase().contains(query))
    }
}

#[cfg(test)]
mod tests {
    use super::{Counts, Facts, Filter, Kind, View};

    fn fact(id: u64, name: &str, kind: Kind, export_failed: bool) -> Facts<'_> {
        Facts {
            id,
            name,
            kind,
            export_failed,
        }
    }

    #[test]
    fn defaults_and_filter_labels_are_stable() {
        let view = View::default();
        assert_eq!(view.query(), "");
        assert_eq!(view.filter(), Filter::All);
        assert!(view.selected_ids().is_empty());
        assert_eq!(Filter::default(), Filter::All);
        assert_eq!(
            Filter::ALL,
            [
                Filter::All,
                Filter::Pending,
                Filter::Done,
                Filter::CompressFailed,
                Filter::ExportFailed,
            ]
        );
        for (filter, label) in
            Filter::ALL
                .into_iter()
                .zip(["全部", "待处理", "已完成", "压缩失败", "导出失败"])
        {
            assert_eq!(filter.to_string(), label);
        }
    }

    #[test]
    fn visible_indices_use_original_positions_without_reordering() {
        let facts = [
            fact(500, "other.png", Kind::Pending, false),
            fact(90, "photo-first.png", Kind::Pending, false),
            fact(4, "photo-done.png", Kind::Done, false),
            fact(33, "notes.txt", Kind::Pending, false),
            fact(7, "PHOTO-last.PNG", Kind::Pending, false),
        ];
        let mut view = View::default();
        view.set_query("photo");
        view.set_filter(Filter::Pending);
        let indices = view.visible_indices(facts);
        assert_eq!(indices, vec![1, 4]);
        let ids: Vec<_> = indices.iter().map(|&index| facts[index].id).collect();
        assert_eq!(ids, vec![90, 7]);
        assert_eq!(view.counts(facts).visible, 2);
    }

    #[test]
    fn search_trims_and_lowercases_unicode_names_but_preserves_entered_text() {
        let facts = [
            fact(1, "Family.JPG", Kind::Pending, false),
            fact(2, "big-FAMILY-portrait.png", Kind::Pending, false),
            fact(3, "notes.txt", Kind::Pending, false),
            fact(4, "旅行-ÉTÉ.PNG", Kind::Pending, false),
            fact(5, "ПРИВЕТ.JPG", Kind::Pending, false),
        ];
        let mut view = View::default();
        for (query, expected) in [
            ("  FaMiLy \n", vec![0, 1]),
            ("  été  ", vec![3]),
            ("旅行", vec![3]),
            ("привет", vec![4]),
        ] {
            assert!(view.set_query(query));
            assert_eq!(view.query(), query);
            assert_eq!(view.visible_indices(facts), expected);
        }
    }

    #[test]
    fn whitespace_query_matches_all_names_but_still_obeys_the_filter() {
        let facts = [
            fact(1, "a.png", Kind::Pending, false),
            fact(2, "某.JPG", Kind::Working, false),
            fact(3, "", Kind::Done, false),
        ];
        let mut view = View::default();
        view.set_query("\t \n\u{2003}");
        assert_eq!(view.query(), "\t \n\u{2003}");
        assert_eq!(view.visible_indices(facts), vec![0, 1, 2]);
        view.set_filter(Filter::Pending);
        assert_eq!(view.visible_indices(facts), vec![0]);
    }

    #[test]
    fn status_filters_keep_compression_and_export_failures_separate() {
        let facts = [
            fact(1, "pending.png", Kind::Pending, false),
            fact(2, "working.png", Kind::Working, false),
            fact(3, "done.png", Kind::Done, false),
            fact(4, "compress-failed.png", Kind::Failed, false),
            fact(5, "export-failed.png", Kind::Done, true),
            fact(6, "failed-with-export-flag.png", Kind::Failed, true),
            fact(7, "pending-with-export-flag.png", Kind::Pending, true),
            fact(8, "working-with-export-flag.png", Kind::Working, true),
        ];
        let mut view = View::default();
        for (filter, expected) in [
            (Filter::All, vec![0, 1, 2, 3, 4, 5, 6, 7]),
            (Filter::Pending, vec![0, 6]),
            (Filter::Done, vec![2, 4]),
            (Filter::CompressFailed, vec![3, 5]),
            (Filter::ExportFailed, vec![4]),
        ] {
            view.set_filter(filter);
            assert_eq!(view.visible_indices(facts), expected, "{filter:?}");
        }
    }

    #[test]
    fn selection_uses_sorted_stable_ids_and_is_idempotent() {
        let mut view = View::default();
        for id in [100, 4, 9, 100] {
            view.set_selected(id, true);
        }
        assert_eq!(view.selected_ids(), vec![4, 9, 100]);
        assert!(view.is_selected(9));
        assert!(!view.is_selected(999));
        for id in [999, 9, 9] {
            view.set_selected(id, false);
        }
        assert_eq!(view.selected_ids(), vec![4, 100]);
        view.clear_selection();
        assert!(view.selected_ids().is_empty());
    }

    #[test]
    fn visible_selection_reports_none_some_all_and_empty() {
        let mut view = View::default();
        view.set_selected(90, true);
        assert_eq!(view.visible_selection([]), (false, false));
        assert_eq!(view.visible_selection([1, 2]), (false, false));
        view.set_selected(1, true);
        assert_eq!(view.visible_selection([1, 2]), (false, true));
        view.set_selected(2, true);
        assert_eq!(view.visible_selection([1, 2]), (true, false));
        assert_eq!(view.visible_selection([1, 1, 2]), (true, false));
        assert_eq!(view.visible_selection([]), (false, false));
        view.set_selected(1, false);
        assert_eq!(view.visible_selection([1, 2]), (false, true));
    }

    #[test]
    fn selecting_visible_ids_preserves_hidden_selection() {
        let facts = [
            fact(1, "show-first.png", Kind::Pending, false),
            fact(2, "hidden.png", Kind::Pending, false),
            fact(3, "show-last.png", Kind::Done, false),
        ];
        let mut view = View::default();
        view.set_query("show");
        view.set_selected(2, true);
        let visible_ids: Vec<_> = view
            .visible_indices(facts)
            .into_iter()
            .map(|index| facts[index].id)
            .collect();
        view.set_visible_selected(visible_ids.iter().copied(), true);
        assert_eq!(view.selected_ids(), vec![1, 2, 3]);
        assert_eq!(
            view.visible_selection(visible_ids.iter().copied()),
            (true, false)
        );
        view.set_visible_selected(visible_ids, false);
        assert_eq!(view.selected_ids(), vec![2]);
        assert_eq!(view.counts(facts).hidden_selected, 1);
        view.set_visible_selected([], true);
        view.set_visible_selected([], false);
        assert_eq!(view.selected_ids(), vec![2]);
    }

    #[test]
    fn query_noop_preserves_selection_but_any_text_change_clears_it() {
        let mut view = View::default();
        assert!(!view.set_query(String::new()));
        view.set_selected(7, true);
        assert!(!view.set_query(""));
        assert!(view.is_selected(7));
        assert!(view.set_query(" photo "));
        assert!(view.selected_ids().is_empty());
        view.set_selected(7, true);
        assert!(!view.set_query(" photo "));
        assert!(view.is_selected(7));
        // Matching is equivalent, but the entered value actually changed.
        assert!(view.set_query("PHOTO"));
        assert_eq!(view.query(), "PHOTO");
        assert!(view.selected_ids().is_empty());
    }

    #[test]
    fn filter_noop_preserves_selection_but_manual_change_clears_it() {
        let mut view = View::default();
        view.set_query("photo");
        view.set_selected(1, true);
        assert!(!view.set_filter(Filter::All));
        assert!(view.is_selected(1));
        assert!(view.set_filter(Filter::Pending));
        assert!(view.selected_ids().is_empty());
        view.set_selected(1, true);
        view.set_selected(2, true);
        assert!(!view.set_filter(Filter::Pending));
        assert_eq!(view.selected_ids(), vec![1, 2]);
        assert!(view.set_filter(Filter::ExportFailed));
        assert_eq!(view.filter(), Filter::ExportFailed);
        assert!(view.selected_ids().is_empty());
        assert_eq!(view.query(), "photo");
    }

    #[test]
    fn background_status_changes_and_reordering_preserve_selection_by_id() {
        let before = [
            fact(10, "other.png", Kind::Working, false),
            fact(20, "chosen-one.png", Kind::Pending, false),
            fact(30, "chosen-two.png", Kind::Done, false),
        ];
        let mut view = View::default();
        view.set_query("chosen");
        view.set_filter(Filter::Pending);
        view.set_selected(20, true);
        view.set_selected(30, true);
        assert_eq!(view.visible_indices(before), vec![1]);
        assert_eq!(view.counts(before).hidden_selected, 1);

        let changed = [
            fact(30, "chosen-two.png", Kind::Failed, false),
            fact(20, "chosen-one.png", Kind::Working, false),
            fact(10, "other.png", Kind::Pending, false),
            fact(40, "chosen-new.png", Kind::Pending, false),
        ];
        view.retain_ids(changed.iter().map(|fact| fact.id));
        assert_eq!(view.visible_indices(changed), vec![3]);
        assert_eq!(view.selected_ids(), vec![20, 30]);
        assert!(!view.is_selected(40));
        let counts = view.counts(changed);
        assert_eq!(counts.hidden_selected, 2);
        assert_eq!(
            (counts.compressible, counts.retryable, counts.exportable),
            (1, 1, 0)
        );

        let finished = [
            fact(20, "chosen-one.png", Kind::Done, false),
            fact(30, "chosen-two.png", Kind::Done, true),
            fact(40, "chosen-new.png", Kind::Pending, false),
        ];
        view.retain_ids(finished.iter().map(|fact| fact.id));
        assert_eq!(view.selected_ids(), vec![20, 30]);
        assert_eq!(view.visible_indices(finished), vec![2]);
        let counts = view.counts(finished);
        assert_eq!(counts.hidden_selected, 2);
        assert_eq!(
            (counts.compressible, counts.retryable, counts.exportable),
            (0, 0, 2)
        );
    }

    #[test]
    fn pruning_orphans_never_selects_new_or_readded_ids() {
        let mut view = View::default();
        for id in [5, 10, 77] {
            view.set_selected(id, true);
        }
        view.retain_ids([5, 10, 15]);
        assert_eq!(view.selected_ids(), vec![5, 10]);
        assert!(!view.is_selected(15));
        view.retain_ids([10, 15]);
        assert_eq!(view.selected_ids(), vec![10]);
        view.retain_ids([5, 10, 15, 25]);
        assert_eq!(view.selected_ids(), vec![10]);
        assert!(!view.is_selected(5));
        assert!(!view.is_selected(25));
        view.retain_ids([]);
        assert!(view.selected_ids().is_empty());
    }

    #[test]
    fn counts_ignore_stale_ids_and_include_only_selected_existing_eligibility() {
        let facts = [
            fact(1, "match-pending.png", Kind::Pending, false),
            fact(2, "match-working.png", Kind::Working, false),
            fact(3, "match-done.png", Kind::Done, false),
            fact(4, "hidden-compress.png", Kind::Failed, false),
            fact(5, "hidden-export.png", Kind::Done, true),
            fact(6, "match-unselected-pending.png", Kind::Pending, false),
            fact(7, "hidden-unselected-failed.png", Kind::Failed, true),
            fact(8, "match-unselected-done.png", Kind::Done, false),
        ];
        let mut view = View::default();
        view.set_query("match");
        for id in [5, 3, 4, 2, 1, 99] {
            view.set_selected(id, true);
        }
        let counts = view.counts(facts);
        assert_eq!(
            counts,
            Counts {
                total: 8,
                visible: 5,
                selected: 5,
                hidden_selected: 2,
                compressible: 2,
                retryable: 1,
                exportable: 2,
            }
        );
        assert_eq!(counts.selected - counts.compressible, 3);
        assert_eq!(counts.selected - counts.retryable, 4);
        assert_eq!(counts.selected - counts.exportable, 3);
        // Counting is read-only; pruning remains an explicit operation.
        assert!(view.is_selected(99));
        view.retain_ids(facts.iter().map(|fact| fact.id));
        assert!(!view.is_selected(99));
        assert_eq!(view.counts(facts), counts);
    }

    #[test]
    fn zero_matches_keep_existing_selections_hidden_and_eligible() {
        let facts = [
            fact(1, "pending.png", Kind::Pending, false),
            fact(2, "done.png", Kind::Done, true),
            fact(3, "failed.png", Kind::Failed, false),
        ];
        let mut view = View::default();
        view.set_query("missing");
        view.set_filter(Filter::Done);
        for id in [1, 2, 3] {
            view.set_selected(id, true);
        }
        assert!(view.visible_indices(facts).is_empty());
        assert_eq!(
            view.counts(facts),
            Counts {
                total: 3,
                visible: 0,
                selected: 3,
                hidden_selected: 3,
                compressible: 2,
                retryable: 1,
                exportable: 1,
            }
        );
        assert_eq!(view.visible_selection([]), (false, false));
        view.set_visible_selected([], false);
        assert_eq!(view.selected_ids(), vec![1, 2, 3]);
    }

    #[test]
    fn empty_queue_has_zero_counts_even_with_stale_selection() {
        let facts: [Facts<'static>; 0] = [];
        let mut view = View::default();
        view.set_selected(1, true);
        assert!(view.visible_indices(facts).is_empty());
        assert_eq!(view.counts(facts), Counts::default());
        assert_eq!(view.visible_selection([]), (false, false));
        assert_eq!(view.selected_ids(), vec![1]);
        view.retain_ids([]);
        assert!(view.selected_ids().is_empty());
    }
}
