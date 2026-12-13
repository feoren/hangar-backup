//! The migrations are part of the binary; without this line Cargo does not notice a new one.

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
