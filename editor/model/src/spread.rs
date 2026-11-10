//! The order of search results that fit equally (`instruments`, `find`). The first rows come from
//! different groups (packs, plugin folders) and measure differently, so they show the range of
//! what fits. The same results always come in the same order: nothing is random.
//!
//! `tools/music/daw/library.py` has the same rules (`spread_order`, `thirds`) for its `find`.

use std::collections::BTreeMap;

/// One result to place.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// What it belongs to: a pack, or a plugin and its preset folder.
    pub group: String,
    /// Where its sound comes in the round of sounds, from 0 to `places` - 1. Results with the same
    /// number sound alike.
    pub place: usize,
    /// A text that is different for every result. Ties go by it.
    pub id: String,
}

/// The order to show `items` in, as indexes into `items`.
///
/// - Groups take turns: one result from each, then a second from each. The group with the most
///   results goes first; groups of the same size go by name.
/// - Inside a group, sounds take turns the same way, and each group starts at a different sound.
pub fn order(items: &[Item], places: usize) -> Vec<usize> {
    let places = places.max(1);
    let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, it) in items.iter().enumerate() {
        groups.entry(it.group.as_str()).or_default().push(i);
    }
    let mut groups: Vec<(&str, Vec<usize>)> = groups.into_iter().collect();
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(b.0)));
    // (turn in the group, group, index)
    let mut out: Vec<(usize, usize, usize)> = Vec::with_capacity(items.len());
    for (j, (_, members)) in groups.iter_mut().enumerate() {
        members.sort_by(|&a, &b| items[a].place.cmp(&items[b].place).then_with(|| items[a].id.cmp(&items[b].id)));
        // (how many of the same sound came before it, the sound's turn in this group, index)
        let mut turns: Vec<(usize, usize, usize)> = Vec::with_capacity(members.len());
        let mut before = 0;
        for (n, &i) in members.iter().enumerate() {
            before = if n > 0 && items[members[n - 1]].place == items[i].place { before + 1 } else { 0 };
            turns.push((before, (items[i].place % places + places - j % places) % places, i));
        }
        // sorted by place then id above, so equal keys can't happen: the order is fixed
        turns.sort();
        out.extend(turns.into_iter().enumerate().map(|(turn, (_, _, i))| (turn, j, i)));
    }
    out.sort();
    out.into_iter().map(|(_, _, i)| i).collect()
}

/// Which third of the values each one is in: 0 for the lowest third, 2 for the highest. Equal
/// values are in the same third. A missing value counts as the middle third.
pub fn thirds(values: &[Option<f64>]) -> Vec<usize> {
    let mut known: Vec<f64> = values.iter().flatten().copied().collect();
    known.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    values
        .iter()
        .map(|v| match v {
            Some(v) => known.partition_point(|x| x < v) * 3 / known.len(),
            None => 1,
        })
        .collect()
}

/// The place in a round of nine for a result in third `a` of one measurement and third `b` of
/// another. Neighbours in the round differ in both.
pub fn place_of(a: usize, b: usize) -> usize {
    a + 3 * ((b + 3 - a) % 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(group: &str, place: usize, id: &str) -> Item {
        Item { group: group.into(), place, id: id.into() }
    }

    #[test]
    fn groups_take_turns_and_the_biggest_goes_first() {
        let items = vec![item("a", 0, "a1"), item("a", 0, "a2"), item("a", 0, "a3"), item("b", 0, "b1"), item("c", 0, "c1"), item("c", 0, "c2")];
        let got: Vec<&str> = order(&items, 9).into_iter().map(|i| items[i].id.as_str()).collect();
        assert_eq!(got, ["a1", "c1", "b1", "a2", "c2", "a3"]);
    }

    #[test]
    fn sounds_take_turns_inside_a_group_and_groups_start_at_different_sounds() {
        let items = vec![item("a", 0, "a-dark-1"), item("a", 0, "a-dark-2"), item("a", 1, "a-bright"), item("b", 0, "b-dark"), item("b", 1, "b-bright")];
        let got: Vec<&str> = order(&items, 9).into_iter().map(|i| items[i].id.as_str()).collect();
        assert_eq!(got, ["a-dark-1", "b-bright", "a-bright", "b-dark", "a-dark-2"]);
    }

    #[test]
    fn the_order_does_not_depend_on_the_order_given() {
        let mut items = vec![item("a", 2, "x"), item("b", 1, "y"), item("a", 1, "z"), item("b", 2, "w"), item("c", 0, "v")];
        let ids = |items: &[Item]| order(items, 9).into_iter().map(|i| items[i].id.clone()).collect::<Vec<_>>();
        let first = ids(&items);
        items.reverse();
        assert_eq!(ids(&items), first);
    }

    #[test]
    fn thirds_split_by_rank_and_missing_values_are_the_middle() {
        let v = [Some(5.0), Some(1.0), None, Some(3.0), Some(1.0), Some(9.0), Some(7.0)];
        assert_eq!(thirds(&v), [1, 0, 1, 1, 0, 2, 2]);
        // equal values are never split
        assert_eq!(thirds(&[Some(2.0), Some(2.0), Some(2.0), Some(2.0), Some(40.0), Some(300.0)]), [0, 0, 0, 0, 2, 2]);
        assert!(thirds(&[]).is_empty());
    }

    #[test]
    fn the_round_of_nine_visits_every_pair_once_and_neighbours_differ_in_both() {
        let mut at = vec![None; 9];
        for a in 0..3 {
            for b in 0..3 {
                assert!(at[place_of(a, b)].replace((a, b)).is_none());
            }
        }
        for w in at.windows(2) {
            let ((a1, b1), (a2, b2)) = (w[0].unwrap(), w[1].unwrap());
            assert!(a1 != a2 && b1 != b2, "{w:?}");
        }
    }
}
