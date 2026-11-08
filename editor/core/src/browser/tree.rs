//! The browser's tree: packs with their folders, the sample types, and the most used tags.
//! Plugins and projects are added by the panel from their own lists.
//!
//! A node says what it shows: `query` is the text the search box takes (the `find` syntax) and
//! `scope` limits the ids to a pack or a folder of a pack. The ids of the index are the folders
//! as written by `library.py` (`pack/folder/folder/name`), so the folders come from the ids and
//! their names from the file paths.

use super::library::Library;
use music_model::userlib::UserLib;
use serde::Serialize;
use std::collections::BTreeMap;

/// Tags shown, and the fewest samples a tag needs to be listed.
pub const TAG_LIMIT: usize = 60;
pub const TAG_MIN_COUNT: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Node {
    /// Unique among all nodes: `packs`, `pack:edmprod_analog`, `dir:edmprod_analog/korg_microkorg/`.
    pub id: String,
    pub label: String,
    /// Samples under the node (0 for a node that only holds others).
    pub count: usize,
    /// The search text this node sets.
    pub query: String,
    /// Only ids that start with this.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// Only the samples the user starred.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub starred: bool,
    pub children: Vec<Node>,
}

#[derive(Default)]
struct Dir {
    /// Folder names as on disk, joined with " / " when single-child folders are merged.
    label: String,
    count: usize,
    direct: usize,
    kids: BTreeMap<String, Dir>,
}

/// The folder names on disk for an id with `n` folders between the pack and the file name: the
/// last `n` folders of the file's path. None when the path doesn't have that many.
fn disk_folders(path: Option<&str>, n: usize) -> Option<Vec<String>> {
    if n == 0 {
        return Some(vec![]);
    }
    let p = path?;
    let parts: Vec<&str> = p.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    if parts.len() < n + 1 {
        return None;
    }
    Some(parts[parts.len() - 1 - n..parts.len() - 1].iter().map(|s| s.to_string()).collect())
}

fn dir_nodes(prefix: &str, dir: &Dir) -> Vec<Node> {
    dir.kids
        .iter()
        .map(|(slug, d)| {
            // a folder that holds only one folder and no samples joins it: "a / b"
            let (mut label, mut cur, mut pre) = (d.label.clone(), d, format!("{prefix}{slug}/"));
            while cur.direct == 0 && cur.kids.len() == 1 {
                let (s2, d2) = cur.kids.iter().next().unwrap();
                label = format!("{label} / {}", d2.label);
                pre = format!("{pre}{s2}/");
                cur = d2;
            }
            Node { id: format!("dir:{pre}"), label, count: cur.count, query: String::new(), scope: Some(pre.clone()), children: dir_nodes(&pre, cur), ..Default::default() }
        })
        .collect()
}

/// Packs (with their folders), Types and Tags.
pub fn samples_tree(lib: &Library, user: &UserLib) -> Vec<Node> {
    let mut packs: BTreeMap<String, Dir> = BTreeMap::new();
    let mut types: BTreeMap<String, usize> = BTreeMap::new();
    let mut tags: BTreeMap<String, usize> = BTreeMap::new();
    let (mut loops, mut shots, mut instruments, mut total) = (0usize, 0usize, 0usize, 0usize);
    for r in &lib.records {
        if r.is_instrument() {
            instruments += 1;
            continue;
        }
        total += 1;
        if r.kind == "loop" {
            loops += 1;
        } else {
            shots += 1;
        }
        if let Some(t) = &r.ty {
            *types.entry(t.clone()).or_default() += 1;
        }
        for t in &r.tags {
            *tags.entry(t.clone()).or_default() += 1;
        }
        let segs: Vec<&str> = r.id.split('/').collect();
        let pack = packs.entry(r.pack.clone()).or_default();
        pack.count += 1;
        // segs: pack, folders..., name. The pack is the first segment of the id.
        let folders: &[&str] = if segs.len() >= 3 { &segs[1..segs.len() - 1] } else { &[] };
        let names = disk_folders(r.path.as_deref(), folders.len());
        let mut cur = pack;
        if folders.is_empty() {
            cur.direct += 1;
        }
        for (i, f) in folders.iter().enumerate() {
            let label = names.as_ref().map(|n| n[i].clone()).unwrap_or_else(|| f.replace('_', " "));
            cur = cur.kids.entry(f.to_string()).or_insert_with(|| Dir { label, ..Default::default() });
            cur.count += 1;
            if i == folders.len() - 1 {
                cur.direct += 1;
            }
        }
    }
    // the groups and "All" list every record, the catalogue instruments too
    let all = total + instruments;
    let pack_nodes: Vec<Node> = packs
        .iter()
        .map(|(name, d)| {
            let pre = format!("{name}/");
            Node { id: format!("pack:{name}"), label: name.clone(), count: d.count, query: String::new(), scope: Some(pre.clone()), children: dir_nodes(&pre, d), ..Default::default() }
        })
        .collect();
    let leaf = |id: String, label: &str, count: usize, query: String| Node { id, label: label.to_string(), count, query, ..Default::default() };
    let mut by_count: Vec<(&String, &usize)> = types.iter().collect();
    by_count.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let mut type_nodes = vec![leaf("kind:all".into(), "All", all, String::new()), leaf("kind:loop".into(), "Loops", loops, "loop".into()), leaf("kind:one_shot".into(), "One-shots", shots, "one_shot".into())];
    type_nodes.extend(by_count.iter().map(|(t, n)| leaf(format!("type:{t}"), &t.replace('_', " "), **n, format!("type={t}"))));
    if instruments > 0 {
        type_nodes.push(leaf("kind:instrument".into(), "Catalogue instruments", instruments, "instrument".into()));
    }
    let mut tag_list: Vec<(&String, &usize)> = tags.iter().filter(|(_, n)| **n >= TAG_MIN_COUNT).collect();
    tag_list.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    tag_list.truncate(TAG_LIMIT);
    let tag_nodes: Vec<Node> = tag_list.iter().map(|(t, n)| leaf(format!("tag:{t}"), t, **n, (*t).clone())).collect();
    // the user's own marks count only the samples the index still has
    let known = |id: &String| lib.get(id).is_some();
    let stars = user.favourites.iter().filter(|i| known(i)).count();
    let mut mine: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, list) in user.tags.iter().filter(|(i, _)| known(i)) {
        for t in list {
            *mine.entry(t).or_default() += 1;
        }
    }
    let mut mine: Vec<(&str, usize)> = mine.into_iter().collect();
    mine.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let my_nodes: Vec<Node> = mine.iter().map(|(t, n)| leaf(format!("mytag:{t}"), t, *n, format!("tag={t}"))).collect();
    let mut out = vec![Node { id: "favourites".into(), label: "Favourites".into(), count: stars, starred: true, ..Default::default() }];
    if !my_nodes.is_empty() {
        out.push(Node { id: "mytags".into(), label: "My tags".into(), count: 0, children: my_nodes, ..Default::default() });
    }
    out.extend(vec![
        Node { id: "packs".into(), label: "Packs".into(), count: all, children: pack_nodes, ..Default::default() },
        Node { id: "types".into(), label: "Samples by type".into(), count: all, children: type_nodes, ..Default::default() },
        Node { id: "tags".into(), label: "Tags".into(), count: 0, children: tag_nodes, ..Default::default() },
    ]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::library::Record;

    fn rec(id: &str, path: &str, kind: &str, ty: &str, tags: &[&str]) -> Record {
        Record {
            id: id.into(),
            name: id.rsplit('/').next().unwrap().into(),
            pack: id.split('/').next().unwrap().into(),
            kind: kind.into(),
            ty: Some(ty.into()),
            path: Some(path.into()),
            tags: tags.iter().map(|s| s.to_string()).collect(),
            ai_ok: true,
            ..Default::default()
        }
    }

    fn lib() -> Library {
        Library::new(
            vec![
                rec("kits/808s/sparky", "D:/libs/kits/808 Sounds/sparky.wav", "one_shot", "808", &["sparky"]),
                rec("kits/808s/dirty", "D:/libs/kits/808 Sounds/dirty.wav", "one_shot", "808", &["dirty"]),
                rec("kits/loops/drums/beat_a", "D:/libs/kits/Loops/Drums/beat a.wav", "loop", "drum_loop", &[]),
                rec("big/part_1/set_a/x", "D:/libs/big/Part 1/Set A/x.wav", "one_shot", "fx", &[]),
                rec("big/part_1/set_a/y", "D:/libs/big/Part 1/Set A/y.wav", "one_shot", "fx", &[]),
                rec("flat/z", "D:/libs/flat/z.wav", "one_shot", "kick", &[]),
                Record { id: "instrument/organ".into(), name: "organ".into(), pack: "catalogue".into(), kind: "instrument".into(), ai_ok: true, ..Default::default() },
            ],
            String::new(),
        )
    }

    #[test]
    fn packs_hold_their_folders_with_disk_names() {
        let t = samples_tree(&lib(), &UserLib::default());
        let packs = &t[1];
        assert_eq!(packs.label, "Packs");
        let names: Vec<&str> = packs.children.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(names, ["big", "flat", "kits"]);
        let kits = &packs.children[2];
        assert_eq!(kits.count, 3);
        assert_eq!(kits.scope.as_deref(), Some("kits/"));
        let f: Vec<(&str, usize, &str)> = kits.children.iter().map(|n| (n.label.as_str(), n.count, n.scope.as_deref().unwrap())).collect();
        // "loops" holds only "drums": the two join
        assert_eq!(f, [("808 Sounds", 2, "kits/808s/"), ("Loops / Drums", 1, "kits/loops/drums/")]);
        // a chain of single folders joins into one node
        let big = &packs.children[0];
        assert_eq!(big.children.len(), 1);
        assert_eq!(big.children[0].label, "Part 1 / Set A");
        assert_eq!(big.children[0].count, 2);
        assert!(big.children[0].children.is_empty());
        // a pack with no folders
        assert!(packs.children[1].children.is_empty());
        // the group lists every record, the catalogue instrument too
        assert_eq!(packs.count, 7);
    }

    #[test]
    fn types_list_kinds_then_types_by_count() {
        let t = samples_tree(&lib(), &UserLib::default());
        let ty = &t[2];
        let rows: Vec<(String, usize, String)> = ty.children.iter().map(|n| (n.label.clone(), n.count, n.query.clone())).collect();
        assert_eq!(rows[0], ("All".into(), 7, "".into()));
        assert_eq!(rows[1], ("Loops".into(), 1, "loop".into()));
        assert_eq!(rows[2], ("One-shots".into(), 5, "one_shot".into()));
        assert_eq!(rows[3], ("808".into(), 2, "type=808".into()));
        assert_eq!(rows[4], ("fx".into(), 2, "type=fx".into()));
        assert_eq!(rows.last().unwrap().0, "Catalogue instruments");
    }

    #[test]
    fn tags_need_enough_samples() {
        let t = samples_tree(&lib(), &UserLib::default());
        assert!(t[3].children.is_empty());
        let recs: Vec<Record> = (0..TAG_MIN_COUNT).map(|i| rec(&format!("p/s{i}"), &format!("D:/p/s{i}.wav"), "one_shot", "kick", &["punchy"])).collect();
        let t = samples_tree(&Library::new(recs, String::new()), &UserLib::default());
        assert_eq!(t[3].children.len(), 1);
        assert_eq!((t[3].children[0].label.as_str(), t[3].children[0].count, t[3].children[0].query.as_str()), ("punchy", TAG_MIN_COUNT, "punchy"));
    }

    #[test]
    fn the_users_marks_get_their_own_nodes() {
        let none = samples_tree(&lib(), &UserLib::default());
        assert_eq!((none[0].id.as_str(), none[0].count, none[0].starred), ("favourites", 0, true));
        assert!(none.iter().all(|n| n.id != "mytags"));
        let mut u = UserLib::default();
        u.set_favourite("flat/z", true);
        u.set_favourite("gone/old", true);
        u.add_tag("flat/z", "mine");
        u.add_tag("kits/808s/dirty", "mine");
        u.add_tag("kits/808s/dirty", "dark");
        u.add_tag("gone/old", "mine");
        let t = samples_tree(&lib(), &u);
        // a sample the index no longer has isn't counted
        assert_eq!(t[0].count, 1);
        assert_eq!(t[1].id, "mytags");
        let rows: Vec<(&str, usize, &str)> = t[1].children.iter().map(|n| (n.label.as_str(), n.count, n.query.as_str())).collect();
        assert_eq!(rows, [("mine", 2, "tag=mine"), ("dark", 1, "tag=dark")]);
    }

    #[test]
    fn node_ids_are_unique() {
        let t = samples_tree(&lib(), &UserLib::default());
        let mut ids = vec![];
        fn walk(n: &Node, out: &mut Vec<String>) {
            out.push(n.id.clone());
            n.children.iter().for_each(|c| walk(c, out));
        }
        t.iter().for_each(|n| walk(n, &mut ids));
        let mut s = ids.clone();
        s.sort();
        s.dedup();
        assert_eq!(s.len(), ids.len());
    }
}
