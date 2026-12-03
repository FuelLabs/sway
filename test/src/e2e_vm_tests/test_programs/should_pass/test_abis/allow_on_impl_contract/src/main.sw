contract;

#[deprecated]
fn old_api() {}

#[allow(dead_code, deprecated)]
impl Contract {
    fn allowed(unused_parameter: u64) {
        old_api();
    }
}

pub fn control() {
    old_api(); // outside the impl
}
