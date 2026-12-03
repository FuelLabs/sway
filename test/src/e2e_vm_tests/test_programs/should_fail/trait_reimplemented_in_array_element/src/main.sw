script;

trait T { fn tf(self) -> u64; }

struct S {}

fn main() -> u64 {
    let _a = [
        {
            impl T for S { fn tf(self) -> u64 { 1 } }
            impl T for S { fn tf(self) -> u64 { 2 } }
            1u64
        },
        2u64,
    ];
    42
}
