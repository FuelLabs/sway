script;

#[deprecated]
fn old_api() {}

#[deprecated]
#[allow(dead_code)]
const OLD_VALUE: u64 = 7;

struct Example {}

#[allow(dead_code, deprecated)]
impl Example {
    fn unused_allowed(self) {}

    fn inherent(self, unused_allowed_parameter: u64) {
        old_api();
        let _ = __eq({
            let unused_allowed_local = 1u64;
            0u64
        }, 0u64);
    }
}

impl Example {
    fn inherent_control(self, unused_control_parameter: u64) {
        old_api(); // inherent control
        let _ = __eq({
            let unused_control_local = 1u64;
            0u64
        }, 0u64);
    }

    fn unused_control(self) {}
}

trait Allowed {
    const INHERITED: u64 = OLD_VALUE;
    const LOCAL: u64;
    fn allowed(self);
    fn unused_allowed_trait(self);
} {
    fn provided(self) {
        old_api(); // trait-provided body
    }
}

#[allow(dead_code, deprecated)]
impl Allowed for Example {
    const INHERITED: u64;
    const LOCAL: u64 = OLD_VALUE;

    fn allowed(self) {
        old_api();
    }

    fn unused_allowed_trait(self) {}
}

trait Control {
    fn control(self);
    fn unused_control_trait(self);
}

impl Control for Example {
    fn control(self) {
        old_api(); // trait impl control
    }

    fn unused_control_trait(self) {}
}

fn main() {
    let example = Example {};
    example.inherent(0);
    example.inherent_control(0);
    example.allowed();
    example.provided();
    example.control();
}
