script;

// PROVABLE
#[inline(never)]
fn guarded(v: Vec<u64>, i: u64) -> Option<u64> {
    if i < v.len() { v.get(i) } else { None }
}
#[inline(never)]
fn sum_loop(v: Vec<u64>) -> u64 {
    let mut sum = 0;
    let mut i = 0;
    while i < v.len() {
        sum += v.get(i).unwrap();
        i += 1;
    }
    sum
}
// NOT PROVABLE
#[inline(never)]
fn unguarded(v: Vec<u64>, i: u64) -> Option<u64> { v.get(i) }
#[inline(never)]
fn off_by_one(v: Vec<u64>, i: u64) -> Option<u64> {
    if i <= v.len() { v.get(i) } else { None }
}
#[inline(never)]
fn pop_between(v: Vec<u64>, i: u64) -> Option<u64> {
    let mut v = v;
    if i < v.len() {
        let _ = v.pop();
        v.get(i)
    } else { None }
}
#[inline(never)]
fn other_vec(v: Vec<u64>, w: Vec<u64>, i: u64) -> Option<u64> {
    if i < v.len() { w.get(i) } else { None }
}
#[inline(never)]
fn other_index(v: Vec<u64>, i: u64) -> Option<u64> {
    if i < v.len() { v.get(i + 1) } else { None }
}

fn main(i: u64) -> u64 {
    let mut v: Vec<u64> = Vec::new();
    v.push(1);
    v.push(2);
    guarded(v, i).unwrap_or(0) + sum_loop(v) + unguarded(v, i).unwrap_or(0) + off_by_one(v, i).unwrap_or(0)
        + pop_between(v, i).unwrap_or(0) + other_vec(v, v, i).unwrap_or(0) + other_index(v, i).unwrap_or(0)
}
