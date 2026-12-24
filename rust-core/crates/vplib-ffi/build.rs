fn main() {
    println!("cargo:rerun-if-changed=src/vplib.udl");
    uniffi::generate_scaffolding("src/vplib.udl")
        .expect("failed to generate UniFFI scaffolding from src/vplib.udl");
}
