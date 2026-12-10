use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

type Range = (usize, usize, usize, usize);
fn ranges(a: &[&str], b: &[&str]) -> Vec<Range> {
    if a == b {
        return vec![];
    }
    if a.len() == b.len() {
        let mismatches: Vec<_> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
        let changed: HashSet<_> = mismatches.iter().map(|&i| a[i]).collect();
        if mismatches.iter().all(|&i| !changed.contains(b[i])) {
            return mismatches
                .into_iter()
                .map(|i| (i, i + 1, i, i + 1))
                .collect();
        }
    }
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (aend, bend) = (a.len() - suffix, b.len() - suffix);
    let mut index = HashMap::<&str, Vec<usize>>::new();
    for (j, &s) in b.iter().enumerate().take(bend).skip(prefix) {
        index.entry(s).or_default().push(j)
    }
    // Match the earliest longest common contiguous subsequence in each interval.
    let mut queue = vec![(prefix, aend, prefix, bend)];
    let mut matches = vec![];
    while let Some((al, ar, bl, br)) = queue.pop() {
        let mut previous = HashMap::<usize, usize>::new();
        let mut best = (0, 0, 0);
        for (i, &s) in a.iter().enumerate().take(ar).skip(al) {
            let mut next = HashMap::new();
            if let Some(js) = index.get(s) {
                let from = js.partition_point(|&j| j < bl);
                for &j in js[from..].iter().take_while(|&&j| j < br) {
                    let n = 1 + previous.get(&j.wrapping_sub(1)).copied().unwrap_or(0);
                    next.insert(j, n);
                    if n > best.2 {
                        best = (i + 1 - n, j + 1 - n, n)
                    }
                }
            }
            previous = next;
        }
        let (i, j, n) = best;
        if n != 0 {
            matches.push(best);
            if al < i && bl < j {
                queue.push((al, i, bl, j))
            }
            if i + n < ar && j + n < br {
                queue.push((i + n, ar, j + n, br))
            }
        }
    }
    matches.sort_unstable();
    matches.push((aend, bend, 0));
    let (mut i, mut j) = (prefix, prefix);
    let mut changed = vec![];
    for (x, y, n) in matches {
        if i < x || j < y {
            changed.push((i, x, j, y))
        }
        i = x + n;
        j = y + n;
    }
    changed
}
pub fn page(before: &[&str], after: &[&str], start: usize, limit: usize) -> (Vec<Value>, usize) {
    let mut result = Vec::new();
    let mut total = 0;
    for (i, ie, j, je) in ranges(before, after) {
        let n = (ie - i).max(je - j);
        let from = start.saturating_sub(total);
        let to = n.min(start.saturating_add(limit).saturating_sub(total));
        for k in from..to {
            let a = i + k;
            let b = j + k;
            result.push(
                json!({"beforeLine":(a<ie).then_some(a+1),"beforeText":(a<ie).then(||before[a]),
                "afterLine":(b<je).then_some(b+1),"afterText":(b<je).then(||after[b])}),
            );
        }
        total += n;
    }
    (result, total)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_short_diffs_match_recorded_legacy_rows() {
        use sha2::{Digest, Sha256};
        let mut cases = vec![Vec::new()];
        let mut level = cases.clone();
        for _ in 0..4 {
            let mut next = Vec::new();
            for prefix in &level {
                for ch in ["A", "B", "C"] {
                    let mut row = prefix.clone();
                    row.push(ch);
                    next.push(row);
                }
            }
            cases.extend(next.iter().cloned());
            level = next;
        }
        let mut digest = Sha256::new();
        for a in &cases {
            for b in &cases {
                let (rows, total) = page(a, b, 0, 100);
                let (middle, count) = page(a, b, 1, 2);
                assert_eq!(total, count);
                assert_eq!(
                    middle,
                    rows.iter().skip(1).take(2).cloned().collect::<Vec<_>>()
                );
                let mut value = json!([a, b, rows]);
                value.sort_all_objects();
                digest.update(serde_json::to_vec(&value).unwrap());
                digest.update(b"\n");
            }
        }
        assert_eq!(
            format!("{:x}", digest.finalize()),
            "9cf2499b571f9c5def727524b0d2750d23784ce635d987c20829192141c0a576"
        );
    }
    #[test]
    fn distant_repeated_replacements() {
        let a = vec!["x\n"; 6000];
        let mut b = a.clone();
        b[100] = "f\n";
        b[5899] = "g\n";
        let (v, n) = page(&a, &b, 1, 1);
        assert_eq!(n, 2);
        assert_eq!(v[0]["beforeLine"], 5900);
        assert_eq!(v[0]["afterLine"], 5900);
    }
    #[test]
    fn insertion_and_deletion_keep_global_coordinates() {
        let (v, n) = page(&["one", "two", "three"], &["zero", "one", "three"], 0, 10);
        assert_eq!(n, 2);
        assert_eq!(v[0]["beforeLine"], Value::Null);
        assert_eq!(v[0]["afterLine"], 1);
        assert_eq!(v[1]["beforeLine"], 2);
        assert_eq!(v[1]["afterLine"], Value::Null);
    }
}
