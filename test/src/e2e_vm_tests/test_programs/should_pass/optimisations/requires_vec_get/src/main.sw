script;

// The `if` proves the `requires` of `Vec::get`: no bounds check inside of the `if`.
#[inline(never)]
fn get_with_proof(v: Vec<u64>, i: u64) -> Option<u64> {
    if i < v.len() {
        return v.get(i);
    }
    __revert(0)
}

// Nothing proves the `requires` of `Vec::get`: the bounds check must stay.
#[inline(never)]
fn get_no_proof(v: Vec<u64>, i: u64) -> Option<u64> {
    v.get(i)
}

fn main(i: u64) -> bool {
    let mut v: Vec<u64> = Vec::new();
    v.push(1);
    get_with_proof(v, i).is_some() && get_no_proof(v, i).is_some()
}
