//! Writes into the program the versions it measures with: the compiler and, from Cargo.lock, the
//! libraries.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=Cargo.lock");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let v = Command::new(rustc)
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    println!("cargo:rustc-env=CMP_RUSTC={v}");
    let lock = std::fs::read_to_string("Cargo.lock").unwrap_or_default();
    let mut name = String::new();
    let mut found = Vec::new();
    for line in lock.lines() {
        if let Some(n) = line.strip_prefix("name = ") {
            name = n.trim_matches('"').to_string();
        } else if let Some(v) = line.strip_prefix("version = ")
            && ["yrs", "loro", "loro-internal"].contains(&name.as_str())
        {
            found.push(format!("{name} {}", v.trim_matches('"')));
        }
    }
    println!("cargo:rustc-env=CMP_LIBS={}", found.join(", "));
}
